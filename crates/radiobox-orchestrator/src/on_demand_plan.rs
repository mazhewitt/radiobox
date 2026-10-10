//! Episode planning for the on-demand play path — the half of
//! [`crate::on_demand`] that decides WHICH episode of a resolved Tier 1
//! programme to play, split out of `on_demand.rs` when the selector work of
//! `bbc-episode-stepping` pushed that file past the 800-line tripwire.
//!
//! `execute` (in the parent) owns candidate resolution and the play/record/
//! confirm tail; everything from "we know the programme" to "we know the
//! episode, or the question to ask about it" lives here.

use crate::episode_selector::EpisodeSelector;
use crate::ranking::Candidate;
use crate::resolve;
use crate::skills::episode_play::{
    decide_episode_play, resume_point, Announcement, EpisodePlayDecision,
};
use crate::skills::episode_step::{cursor_for, select_for, MissReason, Selected};
use crate::skills::episode_topic;

use super::{EpisodeAsk, EpisodeAskKind};

/// The resolver's maximum `limit` — the whole feed, so a topic phrase can
/// reach the years-old episode people remember (design D15).
const TOPIC_LISTING_LIMIT: u32 = 2000;

/// What the heard-aware branch concluded for a Tier 1 pick.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EpisodePlan {
    /// Play as before this capability: newest item, no pid, no seek. Every
    /// failure mode lands here.
    AsToday,
    /// Play this episode by pid, seeking to `resume_from_s` when set.
    Play {
        episode_pid: String,
        title: String,
        resume_from_s: Option<u32>,
        /// Replace "Playing <label>" with this announcement, when there is one.
        announcement: Option<Announcement>,
        /// This episode was chosen by a selector, so the confirmation names
        /// it ("Playing More or Less, <title>") even without a resume suffix.
        named: bool,
    },
    /// Don't play; ask.
    Ask(EpisodeAsk),
    /// Don't play, don't ask: the selector resolved nothing.
    Miss(MissReason),
}

/// Resolve a classified episode selector against the programme's listing
/// (design D3). `None` means "the listing was unavailable" — the caller then
/// falls open onto [`plan_episode`]'s no-selector path, which is what a plain
/// "play <programme>" would have done.
///
/// Up to two listing calls plus one `/state` read, all on the stepping path
/// only: the unfiltered listing supplies the cursor (`last_played_at` per
/// design D2), and the `edition_of=<cursor>` listing is what the step is taken
/// within, so "the one before" never lands on a World Service cut or a bonus
/// item published in between.
///
/// A [`EpisodeSelector::Resume`] phrase returns `None` (no selector) when
/// there is no cursor or on a Tier 3 pick.
///
/// `episode.decision` is `"step"`, `"resume"` or `"miss"` here, with `episode.miss_reason`
/// on the miss. The `rank_path` lines above are untouched.
pub(crate) async fn plan_selected_episode(
    cfg: &crate::config::Config,
    chosen: &Candidate,
    selector: &EpisodeSelector,
    name: &str,
    can_ask: bool,
) -> Option<EpisodePlan> {
    // A resume phrase on a Tier 3 pick has no per-episode memory to resume
    // from: it is "no selector", never the Tier 3 miss.
    if matches!(selector, EpisodeSelector::Resume) && chosen.source.as_deref() != Some("tier1") {
        return None;
    }

    // Tier 3 has no RSS listing to step through, and playing the brand's
    // newest item instead would silently ignore the selector.
    if chosen.source.as_deref() != Some("tier1") {
        tracing::info!(
            programme_id = %chosen.programme_id,
            source = ?chosen.source,
            episode.decision = "miss",
            episode.miss_reason = MissReason::Tier3.as_str(),
            "episode selector on a non-Tier-1 pick"
        );
        return Some(EpisodePlan::Miss(MissReason::Tier3));
    }

    let listing = match resolve::programme_episodes(cfg, &chosen.programme_id, None).await {
        Ok(listing) => listing,
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id = %chosen.programme_id,
                episode.decision = "listing_unavailable",
                "episode listing unavailable for a selector; playing the newest episode as before"
            );
            return None;
        }
    };

    // A failed `/state` read is not a failed turn: the cursor then comes from
    // the listing's `last_played_at` alone (design D2 rule 2).
    let snapshot = match resolve::playback_state(cfg).await {
        Ok(envelope) => Some(resolve::PlaybackSnapshot::from_envelope(&envelope)),
        Err(err) => {
            tracing::warn!(
                ?err,
                "playback state unavailable; cursor falls back to last_played_at"
            );
            None
        }
    };
    let cursor = cursor_for(&chosen.programme_id, snapshot.as_ref(), &listing.episodes);

    // A resume phrase plays the cursor episode from its own memory; with no
    // cursor it is "no selector".
    if matches!(selector, EpisodeSelector::Resume) {
        let cursor = cursor?;
        let episode = find_cursor_episode(cfg, &chosen.programme_id, &cursor, &listing).await?;
        let resume_from_s = resume_point(&episode);
        tracing::info!(
            programme_id = %chosen.programme_id,
            episode.decision = "resume",
            episode.resume_from_s = resume_from_s,
            episode_pid = %episode.episode_pid,
            "on-demand episode resumed by phrase"
        );
        return Some(EpisodePlan::Play {
            episode_pid: episode.episode_pid,
            title: episode.title,
            resume_from_s,
            announcement: None,
            named: true,
        });
    }

    // A topic phrase is scored over the WHOLE feed (design D15), not stepped
    // through, so it takes its own listing call and never needs an anchor: with
    // a cursor the search stays in that cursor's edition, without one it spans
    // the unfiltered feed.
    if let EpisodeSelector::Topic(phrase) = selector {
        return plan_topic(cfg, chosen, phrase, name, can_ask, cursor.as_deref()).await;
    }

    // The edition anchor: the cursor's edition, or — for a date, which needs no
    // cursor — the newest entry's (design D8). A relative ordinal without a
    // cursor has nothing to step from and is a miss before any second fetch.
    let anchor = match cursor.clone() {
        Some(cursor) => cursor,
        None => match selector {
            EpisodeSelector::RelativeOrdinal(_) => {
                tracing::info!(
                    programme_id = %chosen.programme_id,
                    episode.decision = "miss",
                    episode.miss_reason = MissReason::NothingPlaying.as_str(),
                    "no cursor for a relative episode step"
                );
                return Some(EpisodePlan::Miss(MissReason::NothingPlaying));
            }
            _ => match listing.episodes.first() {
                Some(newest) => newest.episode_pid.clone(),
                None => {
                    tracing::info!(
                        programme_id = %chosen.programme_id,
                        episode.decision = "miss",
                        episode.miss_reason = MissReason::NothingPlaying.as_str(),
                        "empty episode listing for a selector"
                    );
                    return Some(EpisodePlan::Miss(MissReason::NothingPlaying));
                }
            },
        },
    };

    let edition = match resolve::programme_episodes(cfg, &chosen.programme_id, Some(&anchor)).await
    {
        Ok(edition) => edition,
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id = %chosen.programme_id,
                episode.decision = "listing_unavailable",
                "edition listing unavailable for a selector; playing the newest episode as before"
            );
            return None;
        }
    };

    let today = chrono::Local::now().date_naive();
    match select_for(selector, cursor.as_deref(), &edition.episodes, today) {
        Selected::Play(episode) => {
            let resume_from_s = resume_point(&episode);
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "step",
                episode.resume_from_s = resume_from_s,
                episode_pid = %episode.episode_pid,
                "on-demand episode selected"
            );
            Some(EpisodePlan::Play {
                episode_pid: episode.episode_pid,
                title: episode.title,
                resume_from_s,
                announcement: None,
                named: true,
            })
        }
        Selected::AskBeforeNewest { before } => {
            // Nothing newer exists. A channel that cannot ask must not replay
            // the newest, so it gets the miss instead.
            if !can_ask {
                tracing::info!(
                    programme_id = %chosen.programme_id,
                    episode.decision = "miss",
                    episode.miss_reason = MissReason::OutOfRange.as_str(),
                    episode.ask_suppressed = true,
                    "next on the newest episode, and this turn cannot ask"
                );
                return Some(EpisodePlan::Miss(MissReason::OutOfRange));
            }
            let latest = edition.episodes.first().cloned()?;
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "ask",
                offered_episode_pid = %before.episode_pid,
                "next on the newest episode: offering the one before"
            );
            Some(EpisodePlan::Ask(EpisodeAsk {
                kind: EpisodeAskKind::BeforeNewest,
                query: name.to_string(),
                programme_id: chosen.programme_id.clone(),
                candidate: before,
                latest,
            }))
        }
        Selected::Miss(reason) => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "miss",
                episode.miss_reason = reason.as_str(),
                "episode selector resolved nothing"
            );
            Some(EpisodePlan::Miss(reason))
        }
    }
}

/// The listing entry for a resume phrase's cursor. The default listing holds
/// only the newest 50, but a cursor can be years old (reached by a topic
/// search, then paused), so a miss there is looked up in the whole feed
/// (`limit=2000`, design D15) before giving up. `None` — the pid is in no
/// listing, or the wide fetch failed — falls open to "no selector".
async fn find_cursor_episode(
    cfg: &crate::config::Config,
    programme_id: &str,
    cursor: &str,
    listing: &resolve::EpisodeListing,
) -> Option<resolve::Episode> {
    if let Some(episode) = listing.episodes.iter().find(|e| e.episode_pid == cursor) {
        return Some(episode.clone());
    }
    match resolve::programme_episodes_with_limit(cfg, programme_id, None, Some(TOPIC_LISTING_LIMIT))
        .await
    {
        Ok(wide) => {
            let found = wide.episodes.into_iter().find(|e| e.episode_pid == cursor);
            if found.is_none() {
                tracing::warn!(
                    programme_id,
                    cursor,
                    "resume cursor is not in the programme feed; playing as no selector"
                );
            }
            found
        }
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id,
                cursor,
                episode.decision = "listing_unavailable",
                "whole-feed listing unavailable for a resume cursor; playing as no selector"
            );
            None
        }
    }
}

/// The whole-feed topic search (`bbc-episode-topic-and-list` D15).
///
/// One listing call at `limit=2000` — in addition to the caller's cursor
/// lookup (the default-cap listing plus `/state`) — restricted to `cursor`'s
/// edition when there is a cursor. `None` back means "fall open onto the
/// no-selector path", which covers a listing failure and a phrase with
/// nothing topical left once filler, the programme's own name and the word
/// "episode" are removed.
///
/// Journal contract: `episode.decision = "topic"` with
/// `episode.topic_outcome = "play" | "ask" | "miss"`.
async fn plan_topic(
    cfg: &crate::config::Config,
    chosen: &Candidate,
    phrase: &str,
    name: &str,
    can_ask: bool,
    cursor: Option<&str>,
) -> Option<EpisodePlan> {
    // "play the More or Less about the", "more or less", "the episode": nothing
    // topical is left once filler, the programme's own name and "episode" are
    // removed. That is not a miss — it is the same turn as one with no
    // selector at all (task 3.1's note), so fall open before spending a
    // 900 KB listing call on it. Scoring the raw phrase instead would match
    // every entry carrying the brand and ask a spurious three-way question.
    let topic = match episode_topic::searchable_topic(phrase, &chosen.title) {
        Some(topic) => topic,
        None => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "topic",
                episode.topic_outcome = "empty_phrase",
                "topic phrase has nothing topical left; playing as a request with no selector"
            );
            return None;
        }
    };
    let phrase = topic.as_str();

    let listing = match resolve::programme_episodes_with_limit(
        cfg,
        &chosen.programme_id,
        cursor,
        Some(TOPIC_LISTING_LIMIT),
    )
    .await
    {
        Ok(listing) => listing,
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id = %chosen.programme_id,
                episode.decision = "listing_unavailable",
                "topic listing unavailable; playing the newest episode as before"
            );
            return None;
        }
    };

    match episode_topic::decide(phrase, &listing.episodes) {
        episode_topic::TopicDecision::Play(episode) => {
            let resume_from_s = resume_point(&episode);
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "topic",
                episode.topic_outcome = "play",
                episode.resume_from_s = resume_from_s,
                episode_pid = %episode.episode_pid,
                "topic phrase matched one episode"
            );
            Some(EpisodePlan::Play {
                episode_pid: episode.episode_pid,
                title: episode.title,
                resume_from_s,
                announcement: None,
                named: true,
            })
        }
        episode_topic::TopicDecision::Ask(candidates) => {
            // A surface with no dialogue cannot offer a choice. Playing the
            // top guess would be the silent-substitution the spec forbids, so
            // it degrades to the miss — task 3.6 makes it name the titles.
            if !can_ask {
                let titles: Vec<String> =
                    candidates.iter().take(3).map(|e| e.title.clone()).collect();
                tracing::info!(
                    programme_id = %chosen.programme_id,
                    episode.decision = "topic",
                    episode.topic_outcome = "miss",
                    episode.ask_suppressed = true,
                    episode.miss_reason = "ambiguous_topic",
                    episode.candidates = titles.len(),
                    "ambiguous topic phrase, and this turn cannot ask"
                );
                // The titles ride along so the MCP refusal can name them: a
                // caller that cannot be asked still gets what it needs to pick.
                return Some(EpisodePlan::Miss(MissReason::AmbiguousTopic {
                    phrase: phrase.to_string(),
                    titles,
                }));
            }
            let first = candidates.first().cloned()?;
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "topic",
                episode.topic_outcome = "ask",
                episode.candidates = candidates.len(),
                "topic phrase matched several episodes"
            );
            Some(EpisodePlan::Ask(EpisodeAsk {
                kind: EpisodeAskKind::Choose { candidates },
                query: name.to_string(),
                programme_id: chosen.programme_id.clone(),
                // Meaningless for a multi-candidate ask; see `Choose`.
                candidate: first.clone(),
                latest: first,
            }))
        }
        episode_topic::TopicDecision::Miss => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "topic",
                episode.topic_outcome = "miss",
                episode.miss_reason = MissReason::NoTopicMatch.as_str(),
                "topic phrase matched no episode"
            );
            Some(EpisodePlan::Miss(MissReason::NoTopicMatch))
        }
    }
}

/// The spoken list is capped at three titles and is not paged (design D14).
pub(crate) const LIST_MAX: usize = 3;

/// The newest unheard episodes of a resolved programme, for `list_episodes`
/// (`bbc-episode-topic-and-list`, task 4.3).
///
/// `None` means "this programme cannot be listed" — a Tier 3 pick, which has
/// no RSS listing at all, or a listing the resolver could not supply. Both are
/// the spec's "I can't list that programme's episodes." `Some(vec![])` is the
/// different answer "everything recent has been heard".
///
/// The selection runs over the CURSOR'S edition, the same anchor the stepping
/// path uses: the unfiltered listing plus `/state` supply the cursor, and the
/// `edition_of=<cursor>` listing is what the three are drawn from. Without a
/// cursor there is no edition to stay inside, so the unfiltered listing (which
/// has already been fetched) is the list — no second call.
pub(crate) async fn plan_episode_list(
    cfg: &crate::config::Config,
    chosen: &Candidate,
) -> Option<Vec<resolve::Episode>> {
    if chosen.source.as_deref() != Some("tier1") {
        tracing::info!(
            programme_id = %chosen.programme_id,
            source = ?chosen.source,
            episode.decision = "list",
            episode.miss_reason = MissReason::Tier3.as_str(),
            "cannot list the episodes of a non-Tier-1 pick"
        );
        return None;
    }

    let listing = match resolve::programme_episodes(cfg, &chosen.programme_id, None).await {
        Ok(listing) => listing,
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id = %chosen.programme_id,
                episode.decision = "list",
                episode.listing_unavailable = true,
                "episode listing unavailable for a list question"
            );
            return None;
        }
    };

    // A failed `/state` read costs the cursor, not the turn (design D2 rule 2).
    let snapshot = match resolve::playback_state(cfg).await {
        Ok(envelope) => Some(resolve::PlaybackSnapshot::from_envelope(&envelope)),
        Err(err) => {
            tracing::warn!(
                ?err,
                "playback state unavailable; cursor falls back to last_played_at"
            );
            None
        }
    };
    let cursor = cursor_for(&chosen.programme_id, snapshot.as_ref(), &listing.episodes);

    let episodes = match &cursor {
        Some(anchor) => {
            match resolve::programme_episodes(cfg, &chosen.programme_id, Some(anchor)).await {
                Ok(edition) => edition.episodes,
                Err(err) => {
                    // Accepted: the whole turn degrades to the refusal rather
                    // than falling back to the unfiltered listing that just
                    // succeeded — the resolver caches the feed for 60s, so a
                    // failing SECOND call means the resolver itself is unwell.
                    tracing::warn!(
                        ?err,
                        programme_id = %chosen.programme_id,
                        episode.decision = "list",
                        episode.listing_unavailable = true,
                        "edition listing unavailable for a list question"
                    );
                    return None;
                }
            }
        }
        None => listing.episodes,
    };

    let unheard: Vec<resolve::Episode> = episodes
        .into_iter()
        .filter(|e| !e.heard)
        .take(LIST_MAX)
        .collect();
    tracing::info!(
        programme_id = %chosen.programme_id,
        episode.decision = "list",
        episode.list_count = unheard.len(),
        "listed the newest unheard episodes"
    );
    Some(unheard)
}

/// Consult the episode listing for a Tier 1 pick and turn it into a plan.
///
/// Two listing calls at most, and only when the newest episode has been heard:
/// the first learns what the newest episode IS, the second (`edition_of=<its
/// pid>`) is what the OFFER is drawn from, because the More or Less feed
/// interleaves Radio 4, World Service and bonus items and the offer must stay
/// within the anchor's edition. The resolver caches the listing for 60 s, so
/// the second call is cheap.
///
/// `episode.decision` / `episode.resume_from_s` are emitted here. The
/// `rank_path` lines above are untouched (they are a Loki contract).
pub(crate) async fn plan_episode(
    cfg: &crate::config::Config,
    chosen: &Candidate,
    name: &str,
    can_ask: bool,
) -> EpisodePlan {
    if chosen.source.as_deref() != Some("tier1") {
        return EpisodePlan::AsToday;
    }

    let listing = match resolve::programme_episodes(cfg, &chosen.programme_id, None).await {
        Ok(listing) => listing,
        Err(err) => {
            tracing::warn!(
                ?err,
                programme_id = %chosen.programme_id,
                episode.decision = "listing_unavailable",
                "episode listing unavailable; playing the newest episode as before"
            );
            return EpisodePlan::AsToday;
        }
    };

    let decision = match decide_episode_play(&listing.episodes) {
        Some(d) => d,
        None => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "listing_unavailable",
                "empty episode listing; playing the newest episode as before"
            );
            return EpisodePlan::AsToday;
        }
    };

    // The latest is heard: re-fetch restricted to its edition, and draw both
    // the offer and the everything-heard verdict from THAT listing.
    let decision = match decision {
        EpisodePlayDecision::Ask { latest, .. } => {
            // The offer cannot be built without this listing. Playing the
            // latest silently would replay something the user has already
            // heard with no explanation, so play it and SAY so — but never
            // with the everything-heard sentence, which we cannot know is true.
            let cannot_offer = || EpisodePlan::Play {
                episode_pid: latest.episode_pid.clone(),
                title: latest.title.clone(),
                resume_from_s: resume_point(&latest),
                announcement: Some(Announcement::HeardButCannotOffer),
                named: false,
            };
            match resolve::programme_episodes(cfg, &chosen.programme_id, Some(&latest.episode_pid))
                .await
            {
                Ok(edition) => match decide_episode_play(&edition.episodes) {
                    Some(d) => d,
                    None => {
                        tracing::info!(
                            programme_id = %chosen.programme_id,
                            episode.decision = "play_latest_announced",
                            episode.offer_unavailable = true,
                            "empty edition listing; playing the heard latest and saying so"
                        );
                        return cannot_offer();
                    }
                },
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        programme_id = %chosen.programme_id,
                        episode.decision = "play_latest_announced",
                        episode.offer_unavailable = true,
                        "edition listing unavailable; playing the heard latest and saying so"
                    );
                    return cannot_offer();
                }
            }
        }
        other => other,
    };

    match decision {
        EpisodePlayDecision::PlayLatest {
            episode_pid,
            title,
            resume_from_s,
        } => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "play_latest",
                episode.resume_from_s = resume_from_s,
                episode_pid = %episode_pid,
                "on-demand episode decision"
            );
            EpisodePlan::Play {
                episode_pid,
                title,
                resume_from_s,
                announcement: None,
                named: false,
            }
        }
        EpisodePlayDecision::PlayLatestAnnounced {
            episode_pid,
            title,
            resume_from_s,
            announcement,
        } => {
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "play_latest_announced",
                episode.resume_from_s = resume_from_s,
                episode_pid = %episode_pid,
                "on-demand episode decision"
            );
            EpisodePlan::Play {
                episode_pid,
                title,
                resume_from_s,
                announcement: Some(announcement),
                named: false,
            }
        }
        EpisodePlayDecision::Ask { candidate, latest } => {
            if !can_ask {
                // No dialogue surface (MCP, WhatsApp, a turn that already
                // asked). Never a refusal: play the latest, which is what this
                // turn did before the capability existed — but SAY that it is
                // one the user has already heard, rather than replaying it
                // silently.
                tracing::info!(
                    programme_id = %chosen.programme_id,
                    episode.decision = "play_latest_announced",
                    episode.ask_suppressed = true,
                    "on-demand episode decision: cannot ask on this turn"
                );
                return EpisodePlan::Play {
                    episode_pid: latest.episode_pid.clone(),
                    title: latest.title.clone(),
                    resume_from_s: resume_point(&latest),
                    announcement: Some(Announcement::HeardButCannotOffer),
                    named: false,
                };
            }
            tracing::info!(
                programme_id = %chosen.programme_id,
                episode.decision = "ask",
                offered_episode_pid = %candidate.episode_pid,
                "on-demand episode decision"
            );
            EpisodePlan::Ask(EpisodeAsk {
                kind: EpisodeAskKind::UnheardOffer,
                query: name.to_string(),
                programme_id: chosen.programme_id.clone(),
                candidate,
                latest,
            })
        }
    }
}
