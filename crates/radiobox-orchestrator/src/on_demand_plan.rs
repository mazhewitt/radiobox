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

use super::{EpisodeAsk, EpisodeAskKind};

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
/// `episode.decision` is `"step"` or `"miss"` here, with `episode.miss_reason`
/// on the miss. The `rank_path` lines above are untouched.
pub(crate) async fn plan_selected_episode(
    cfg: &crate::config::Config,
    chosen: &Candidate,
    selector: &EpisodeSelector,
    name: &str,
    can_ask: bool,
) -> Option<EpisodePlan> {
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
