use std::sync::Arc;
use std::time::Duration;

use radiobox_voice::ranker::RankResult;
use serde_json::{json, Value};

use crate::episode_selector::EpisodeSelector;
use crate::http::{map_resolve_error, AppError};
use crate::ranker_bands::{Band, RankerBands};
use crate::ranking::{
    select, Candidate, ConfirmTrigger, RankDecision, ResolutionVerdict, CONFIRM_TRIGGER_NONE,
};
use crate::resolve;
use crate::server::ServerState;
use crate::skills::episode_play::{
    encode_episode_candidate_id, episode_confirmation, Announcement,
};
use crate::skills::episode_step::MissReason;

/// The episode-planning half of this module: everything from "we know the
/// programme" to "we know the episode, or the question to ask about it".
#[path = "on_demand_plan.rs"]
pub(crate) mod plan;
use plan::{plan_episode, plan_selected_episode, EpisodePlan};

const SEARCHING_ANNOUNCE_AFTER: Duration = Duration::from_millis(1500);

/// Outcome of consulting the LLM ranker over a candidate subset.
#[derive(Debug, PartialEq)]
pub(crate) enum LlmOutcome {
    /// Play the candidate at this index within the subset sent to the ranker.
    Play(usize),
    /// Refuse the resolution as `unknown_entity`.
    Refuse,
}

/// Pure policy mapping the ranker's result and the plausibility flag to an outcome
/// and the `rank_path` log label. Network-free so the Ollama-unreachable fallback
/// (the part that must never blind-play) is unit-testable without a live model.
///
/// - LLM picked an index → play it (`llm_ranked`).
/// - LLM returned an explicit null → refuse (`llm_none`).
/// - LLM response was malformed / out of range → refuse (`llm_invalid`).
/// - Ollama unreachable AND nothing cleared `MIN_PLAUSIBLE` → refuse, never
///   blind-play a weakly-scored candidate (`fallback_low_confidence`).
/// - Ollama unreachable but ≥1 candidate cleared `MIN_PLAUSIBLE` → no opinion was
///   ever formed; `subset[0]` is the best guess (`fallback_no_opinion`, the rename
///   of `fallback_deterministic` — same condition, same membership of the
///   `log-aggregation` alert's failure set; only the remedy changed).
///
/// The third element of the return is that last arm's *no-opinion* fact, returned
/// rather than re-derived from the `rank_path` string at the call site, so the two
/// cannot drift apart. It is not the same thing as the label: `rank_path` and
/// [`ConfirmTrigger`] are orthogonal dimensions that merely coincide on this one arm.
///
/// The candidate list is deliberately still not an input here — the `phonetic`
/// trigger is evaluated in [`verdict_for_outcome`], which is the function that knows
/// which candidate was chosen.
///
/// A pick that carries a probability (Kev) is banded by `bands` (design D3): a
/// pick below `ask_at` refuses as `llm_none`, a mid-band pick plays but comes back
/// flagged *unsure* (the fourth element), which [`verdict_for_outcome`] turns into
/// an ask. A pick without one (Gemma) plays at any score, as before.
pub(crate) fn classify_llm_outcome(
    ranked: anyhow::Result<RankResult>,
    below_min_plausible: bool,
    bands: &RankerBands,
) -> (LlmOutcome, &'static str, bool, bool) {
    match ranked {
        Ok(RankResult::Picked {
            index,
            confidence: Some(p),
            ..
        }) => match bands.band(p) {
            Band::Play => (LlmOutcome::Play(index), "llm_ranked", false, false),
            Band::Ask => (LlmOutcome::Play(index), "llm_ranked", false, true),
            Band::Refuse => (LlmOutcome::Refuse, "llm_none", false, false),
        },
        Ok(RankResult::Picked { index, .. }) => {
            (LlmOutcome::Play(index), "llm_ranked", false, false)
        }
        Ok(RankResult::NoMatch { .. }) => (LlmOutcome::Refuse, "llm_none", false, false),
        Ok(RankResult::Invalid) => (LlmOutcome::Refuse, "llm_invalid", false, false),
        Err(_) if below_min_plausible => {
            (LlmOutcome::Refuse, "fallback_low_confidence", false, false)
        }
        Err(_) => (LlmOutcome::Play(0), "fallback_no_opinion", true, false),
    }
}

/// Pure mapping from a settled ranker outcome to a [`ResolutionVerdict`] and the
/// confirmation trigger (if any), over the subset the ranker was actually shown (so
/// `Play(idx)` indexes `subset`, never the full candidate list).
///
/// The two no-opinion paths route to `Ambiguous`:
///
/// - `no_opinion` — the ranker never answered, so nothing formed a judgement;
/// - the chosen candidate carries `phonetic: true` — it was matched by sound, on
///   whichever path selected it, **including** an LLM pick (design D6).
///
/// When both apply the trigger is `NoOpinion`: it is the stronger statement,
/// describing a turn in which nothing formed a judgement at all.
///
/// A third, weaker path asks too: `unsure`, a ranker pick in the ask band (design
/// D3). The order is `no_opinion` > `phonetic` > `unsure`.
///
/// As of group 4 an `Ambiguous` verdict no longer plays: `execute` turns it into a
/// [`PlayOutcome::Ask`] over [`offered_shortlist`], and the skill layer opens a
/// `PickFrom` window. The `confirm_trigger` attribute this function also returns
/// keeps measuring both trigger rates in Loki, unchanged.
///
/// Note what is NOT here: `RankDecision::DeterministicClear` never consults this
/// function and so never confirms. That is intentional and matches
/// `content-resolution`'s "The fast path never opens a window" scenario, and it is
/// not a hole in D6's promise — but the reason it is not a hole moved in group 4.
/// It used to be "the resolver keeps a phonetic-only match below
/// `HIGH_CONFIDENCE`", which rested on `RADIOBOX_RESOLVER_HIGH_CONFIDENCE` and
/// `RADIOBOX_RANK_HIGH_CONFIDENCE` — two independent env reads on two different
/// hosts, with no cross-check — agreeing. That was inert while the fast path could
/// not confirm and would have become a silent D6 bypass the moment it could, so
/// task 4.6 replaced it: `select` now refuses to deterministic-clear a
/// `phonetic: true` candidate outright, whatever its score and whatever either
/// threshold is set to, and the resolver additionally caps such a candidate's
/// emitted score (`PHONETIC_SCORE_CAP`).
pub(crate) fn verdict_for_outcome(
    outcome: &LlmOutcome,
    subset: &[&Candidate],
    no_opinion: bool,
    unsure: bool,
) -> (ResolutionVerdict, Option<ConfirmTrigger>) {
    let LlmOutcome::Play(idx) = outcome else {
        return (ResolutionVerdict::Nothing, None);
    };
    let pick = subset[*idx].clone();

    let trigger = if no_opinion {
        Some(ConfirmTrigger::NoOpinion)
    } else if pick.phonetic {
        Some(ConfirmTrigger::Phonetic)
    } else if unsure {
        Some(ConfirmTrigger::Unsure)
    } else {
        None
    };

    match trigger {
        None => (ResolutionVerdict::Confident(pick), None),
        Some(trigger) => {
            // The rest of the shortlist, in the resolver's score-descending order,
            // with the pick removed. Pick-free is the right shape for the TYPE
            // ("the rest"); the question actually put to the user re-inserts the
            // pick at the head — see [`offered_shortlist`], which is where the
            // order, dedupe, pick-inclusion and bound decisions live and are
            // pinned against a real construction (task 4.2).
            let alternatives: Vec<Candidate> = subset
                .iter()
                .enumerate()
                .filter(|(i, _)| i != idx)
                .map(|(_, c)| (*c).clone())
                .collect();
            (
                ResolutionVerdict::Ambiguous { pick, alternatives },
                Some(trigger),
            )
        }
    }
}

/// The most options a spoken `PickFrom` may offer.
///
/// This is a bound on a QUESTION ASKED ALOUD, not a display limit. The prompt is
/// read out in one breath and answered from memory, one round only (D3 — one
/// confirm per turn, so a long list cannot be paged), and every extra option adds
/// ~1.5 s of TTS to a window that closes on a deadline. Three options is about
/// where a spoken list stops being answerable: by the fourth, the first is gone.
pub(crate) const MAX_OFFERED: usize = 3;

/// The candidate set a clarification actually offers, built from the shortlist
/// already in hand — nothing new is fetched.
///
/// Three decisions are made here, and each is pinned by a test built from a real
/// `Ambiguous` construction rather than from a hand-written vector:
///
/// - **Order** is the resolver's score-descending order, inherited from `select`
///   (which sorts) via the subset the ranker was shown. Not re-sorted here.
/// - **The pick is offered, and offered first.** `ResolutionVerdict::Ambiguous`
///   keeps `alternatives` pick-free, which is the right shape for the type, but
///   the question put to the user must include the candidate the box was about to
///   play — omitting it would make the user's most likely intent the one answer
///   they cannot give. `content-resolution` says the same ("offering the
///   highest-scoring one first").
/// - **Deduped by id and by spoken label.** The resolver dedupes by
///   `programme_id`, which is not the same as being unambiguous aloud: the
///   directory carries two entries titled "More or Less" under different PIDs,
///   and "did you mean More or Less, or More or Less?" has no answerable form.
///   The id dedupe matters separately because the id is what the follow-up
///   decider validates an `answer:<id>` against. Known and accepted: the label
///   comparison is `trim().to_lowercase()` with no Unicode normalisation, so two
///   titles differing only in diacritics or quote style would both be offered.
///   Real BBC catalogue titles make that vanishingly unlikely, and normalising
///   here would fork a second title-normalisation rule away from the resolver's
///   canonical scorer, which is the thing `unify-candidate-scoring` exists to
///   prevent.
pub(crate) fn offered_shortlist(pick: &Candidate, alternatives: &[Candidate]) -> Vec<Candidate> {
    let mut offered: Vec<Candidate> = Vec::with_capacity(MAX_OFFERED);
    let mut seen_ids: Vec<String> = Vec::new();
    let mut seen_labels: Vec<String> = Vec::new();

    for c in std::iter::once(pick).chain(alternatives.iter()) {
        if offered.len() == MAX_OFFERED {
            break;
        }
        let label = c.title.trim().to_lowercase();
        if seen_ids.iter().any(|id| id == &c.programme_id) || seen_labels.contains(&label) {
            continue;
        }
        seen_ids.push(c.programme_id.clone());
        seen_labels.push(label);
        offered.push(c.clone());
    }
    offered
}

/// The question a turn asks instead of playing, carried from the resolution
/// decision up to the skill layer that owns the dialogue.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AskUser {
    /// The heard query, for `Clarification::original_query`.
    pub(crate) query: String,
    /// The options to offer, already ordered, deduped and bounded — see
    /// [`offered_shortlist`]. Never empty: an `Ambiguous` verdict always has a
    /// pick, and a closed `PickFrom` with no candidates is unanswerable.
    pub(crate) offered: Vec<Candidate>,
}

/// What a resolve-and-play attempt concluded. **Three outcomes, not two.**
///
/// The `Err` channel deliberately does NOT carry the question. `AppError` means
/// "this turn failed"; an ambiguous resolution is not a failure, it is a
/// question, and smuggling a success-shaped result through the error path would
/// make every call site's `?` silently wrong. So the third outcome is explicit
/// and every caller has to say what it does about it — which is the point, since
/// the answer differs by call site: `dispatch_audio` opens a follow-up window,
/// and a call site with no dialogue surface (the legacy `/mcp/tools/*` endpoints,
/// live radio) refuses via [`PlayOutcome::played_or_refuse`] rather than
/// blind-playing.
#[derive(Debug)]
pub(crate) enum PlayOutcome {
    /// Playback started; the value is the HTTP envelope payload.
    Played(Value),
    /// Nothing played. Ask the user first.
    Ask(AskUser),
    /// Nothing played. The programme resolved cleanly, but its latest episode
    /// has already been heard — offer the newest unheard one first
    /// (`episode-navigation`). A separate outcome from [`PlayOutcome::Ask`]
    /// because the question is about an EPISODE, not about which programme the
    /// user meant, and its window carries a dismissal fallback.
    AskEpisode(EpisodeAsk),
    /// Nothing played. A recognised episode selector resolved no episode
    /// (`bbc-episode-stepping`, design D3). Never a fall back to the newest:
    /// the skill layer speaks "I couldn't find that episode." and the MCP
    /// surface returns `unknown_entity`.
    EpisodeMiss(MissReason),
}

/// Which question an [`EpisodeAsk`] is (design D3, extended by
/// `bbc-episode-topic-and-list`). The prompts differ, and only the unheard
/// offer has a dismissal fallback.
///
/// Neither `Copy` nor `Eq` any more: [`EpisodeAskKind::Choose`] carries its own
/// candidate list, and an [`crate::resolve::Episode`] holds `f64` durations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EpisodeAskKind {
    /// "You've already listened to the latest episode…" — a "no" plays the
    /// latest (`on_dismiss`).
    UnheardOffer,
    /// "That's the newest one. The one before is <title>, shall I play it?"
    /// — a "no" plays nothing.
    BeforeNewest,
    /// "I found a few. A, B, or C. Which one?" — an ambiguous topic match
    /// (and, from task 4.3, the spoken list), at most three candidates in the
    /// order they should be named. A "no" plays nothing.
    ///
    /// The enclosing [`EpisodeAsk`]'s `candidate` and `latest` fields are
    /// meaningless for a multi-candidate ask; both are set to the FIRST
    /// candidate so the one-candidate accessors (`candidate_id`,
    /// `candidate_label`) stay total. Read the candidates from here.
    Choose {
        candidates: Vec<crate::resolve::Episode>,
    },
    /// "The newest ones you haven't heard are A, B, and C. Which one?" — the
    /// spoken list (`list_episodes`, task 4.3). Structurally the same window
    /// as [`EpisodeAskKind::Choose`] (up to three candidates, no dismissal
    /// fallback); only the prompt differs, and at one candidate it becomes the
    /// yes/no "Shall I play it?" the existing pre-check answers.
    ListOffer {
        candidates: Vec<crate::resolve::Episode>,
    },
}

/// The unheard-episode offer, carried from the resolution decision up to the
/// skill layer that owns the dialogue.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EpisodeAsk {
    /// Which of the two episode questions this is.
    pub(crate) kind: EpisodeAskKind,
    /// The heard query, for `Clarification::original_query` and the spoken
    /// programme label in either outcome's confirmation.
    pub(crate) query: String,
    /// The Tier 1 programme the episodes belong to.
    pub(crate) programme_id: String,
    /// The newest UNHEARD episode of the latest episode's edition — what a
    /// "yes" plays.
    pub(crate) candidate: crate::resolve::Episode,
    /// The newest episode (already heard) — what a "no" plays.
    pub(crate) latest: crate::resolve::Episode,
}

impl EpisodeAsk {
    /// Follow-up candidate id for the offered (unheard) episode.
    pub(crate) fn candidate_id(&self) -> String {
        encode_episode_candidate_id(&self.programme_id, &self.candidate.episode_pid)
    }

    /// Follow-up candidate id for the latest episode (the dismissal fallback).
    pub(crate) fn latest_id(&self) -> String {
        encode_episode_candidate_id(&self.programme_id, &self.latest.episode_pid)
    }

    /// The spoken label for the offered episode — the confirmation body the
    /// re-entry turn speaks after "Playing ". It names the programme as well
    /// as the episode because the re-entry receives nothing but this label.
    pub(crate) fn candidate_label(&self) -> String {
        format!("{}, {}", self.query, self.candidate.title)
    }

    /// The spoken label for the latest episode. Just the programme: a "no"
    /// confirms "Playing More or Less", as before this capability.
    pub(crate) fn latest_label(&self) -> String {
        self.query.clone()
    }
}

impl PlayOutcome {
    /// The played envelope, or a refusal, for call sites that cannot ask.
    ///
    /// An unanswerable question is a refusal, never a blind play: that is the
    /// whole point of this change, and it must not be quietly undone by a call
    /// site that has no window to open.
    pub(crate) fn played_or_refuse(self, tool: &str, name: &str) -> Result<Value, AppError> {
        match self {
            PlayOutcome::Played(value) => Ok(value),
            // Unreachable in practice: a caller that cannot ask passes
            // `can_ask: false`, and the episode branch then plays the latest
            // rather than producing this outcome. Stated as a refusal rather
            // than an `unwrap` so a future call site that forgets degrades to
            // "not found" instead of panicking.
            PlayOutcome::AskEpisode(_) | PlayOutcome::Ask(_) => Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!("No confident match for on-demand query: {name}"),
            }),
            // A selector that resolved nothing is a 404, never a play of the
            // newest episode — that silent substitution is what this outcome
            // exists to prevent.
            // An ambiguous topic phrase names its tied candidates: this
            // surface cannot be asked which one, so the titles go back in the
            // refusal for the caller to choose from.
            PlayOutcome::EpisodeMiss(MissReason::AmbiguousTopic { phrase, titles }) => {
                Err(AppError::UnknownEntity {
                    tool: tool.to_string(),
                    message: format!("Several episodes match \"{phrase}\": {}", titles.join("; ")),
                })
            }
            PlayOutcome::EpisodeMiss(reason) => Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!(
                    "No episode matched the selector for {name} ({})",
                    reason.as_str()
                ),
            }),
        }
    }
}

/// `RADIOBOX_ON_DEMAND_RANKING`, read once at startup into
/// `Config.subsystems.on_demand_ranking`.
pub(crate) fn ranking_enabled_from(get: crate::config::subsystems::EnvLookup<'_>) -> bool {
    get("RADIOBOX_ON_DEMAND_RANKING")
        .map(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
        .unwrap_or(false)
}

/// What resolving a programme NAME concluded, before any episode is chosen.
///
/// Split out of [`execute`] so the listing surface
/// (`bbc-episode-topic-and-list`'s `list_episodes`) resolves the programme
/// through exactly the same candidate fetch, ranking and journal lines the
/// play path uses — a list must never name episodes of a different
/// programme from the one "play <name>" would have started.
#[derive(Debug)]
pub(crate) enum ProgrammeResolution {
    /// One programme, confidently. Play it, or list it.
    Chosen(Candidate),
    /// Several plausible programmes: ask which one before doing anything.
    Ask(AskUser),
}

/// Resolve an on-demand programme name to a single candidate.
///
/// Byte-identical to the block that used to open [`execute`], including the
/// "Searching" interstitial and every `rank_path` journal line (a Loki
/// contract).
pub(crate) async fn resolve_programme(
    state: &Arc<ServerState>,
    tool: &str,
    name: &str,
) -> Result<ProgrammeResolution, AppError> {
    let cfg = state.config.as_ref();

    // Race the resolver fetch against a short timer. Catalog short-circuit lands in
    // ~1s; the merged Tier 1 + Tier 3 path takes 5–15s. If the timer fires first,
    // announce "Searching" so the user knows the slow path is running.
    let fetch = resolve::fetch_candidates(cfg, name);
    tokio::pin!(fetch);
    let candidates = tokio::select! {
        result = &mut fetch => result,
        _ = tokio::time::sleep(SEARCHING_ANNOUNCE_AFTER) => {
            if let Some(tts) = state.tts_client.clone() {
                // Task-locals don't cross `tokio::spawn`, so capture this
                // turn's epoch (and the conversation handle) up-front and
                // re-check it inside the spawn: a turn that has already been
                // superseded must not announce "Searching" over a fresher
                // answer (single-response guarantee covers interstitials too,
                // not just the final answer).
                let turn_epoch = crate::conversation::current_turn_epoch();
                let conversation = state.conversation.clone();
                // wake-speaker-warmup: task-locals don't cross `tokio::spawn`
                // either, so capture non-wake eligibility up-front. A `/say` or
                // WhatsApp on-demand search after idle must warm the amp before
                // the "Searching" interstitial (which itself has no wake).
                let warmup_eligible = crate::conversation::warmup_eligible();
                let state_for_warmup = state.clone();
                tokio::spawn(async move {
                    if turn_epoch > 0 && turn_epoch < conversation.epoch().await {
                        tracing::debug!(
                            turn_epoch,
                            "searching announcement skipped: turn superseded before it could speak"
                        );
                        return;
                    }
                    let warmup = warmup_eligible && state_for_warmup.should_warmup_lead_in().await;
                    if let Err(err) = tts.speak_with_warmup("Searching", warmup).await {
                        tracing::debug!(?err, "TTS searching announcement failed");
                    }
                });
            }
            fetch.await
        }
    }
    .map_err(|err| map_resolve_error(tool, err))?;

    let thresholds = state.config.subsystems.rank_thresholds.clone();
    let decision = select(&candidates, &thresholds);
    let ranker = &cfg.subsystems.ranker;
    if let Some(pick) = crate::ranker_backend::answered_pick(ranker, &candidates, &decision, name) {
        return Ok(ProgrammeResolution::Chosen(pick));
    }

    // Every arm settles into one verdict. The `tracing::info!` calls below are a
    // queried contract — the NAS Loki/Grafana stack alerts and dashboards on these
    // exact `rank_path` values, field names and messages — so they are left exactly
    // where and as they were; only what the arms *return* changed.
    let verdict: ResolutionVerdict = match decision {
        RankDecision::DeterministicClear(i) => {
            let c = &candidates[i];
            tracing::info!(
                rank_path = "deterministic_clear",
                chosen_programme_id = %c.programme_id,
                chosen_title = %c.title,
                score = c.score_or_zero(),
                query = %name,
                "on-demand ranked: deterministic clear"
            );
            ResolutionVerdict::Confident(c.clone())
        }

        RankDecision::LowConfidence => {
            // Reserved for the empty-candidate-list case: the search found nothing,
            // so there is genuinely nothing to rank. A populated set that the LLM
            // declines is logged separately as `llm_none`.
            tracing::info!(
                rank_path = "low_confidence",
                query = %name,
                candidate_count = candidates.len(),
                "on-demand ranked: low confidence — empty candidate list"
            );
            ResolutionVerdict::Nothing
        }

        RankDecision::LlmNeeded {
            indices,
            below_min_plausible,
        } => {
            let subset: Vec<&Candidate> = indices.iter().map(|&i| &candidates[i]).collect();
            let titles: Vec<&str> = subset.iter().map(|c| c.title.as_str()).collect();
            let call = crate::ranker_backend::rank(ranker, name, &titles).await;
            let ranked = call.ranked;
            let ollama_err = ranked.as_ref().err().map(|e| e.to_string());
            let llm_reason = match ranked.as_ref() {
                Ok(RankResult::Picked { reason, .. }) => reason.clone(),
                _ => None,
            };
            // Gemma reports no probability, so the bands never apply to it.
            let (outcome, rank_path, no_opinion, unsure) =
                classify_llm_outcome(ranked, below_min_plausible, &call.bands);
            let (verdict, trigger) = verdict_for_outcome(&outcome, &subset, no_opinion, unsure);

            // The Kev events add the ranker's answer (`ranker_backend`); the
            // Gemma events below are unchanged.
            match (&outcome, call.kev.as_ref()) {
                (LlmOutcome::Play(idx), Some(kev)) => kev.selected(
                    rank_path,
                    subset[*idx],
                    *idx,
                    below_min_plausible,
                    trigger
                        .map(ConfirmTrigger::as_str)
                        .unwrap_or(CONFIRM_TRIGGER_NONE),
                    &ollama_err,
                    name,
                ),
                (LlmOutcome::Refuse, Some(kev)) => {
                    kev.refused(rank_path, below_min_plausible, &ollama_err, name)
                }
                (LlmOutcome::Play(idx), None) => {
                    let c = subset[*idx];
                    // `confirm_trigger` is its own attribute, never a `rank_path`
                    // value: a phonetic confirm fires on turns where the ranker was
                    // alive and picked, and folding it into `rank_path` would move an
                    // LLM-branch success out of the ranker-health alert's denominator.
                    tracing::info!(
                        rank_path,
                        chosen_programme_id = %c.programme_id,
                        chosen_title = %c.title,
                        chosen_index = *idx,
                        below_min_plausible,
                        confirm_trigger = trigger
                            .map(ConfirmTrigger::as_str)
                            .unwrap_or(CONFIRM_TRIGGER_NONE),
                        llm_reason = ?llm_reason,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: candidate selected"
                    );
                }
                (LlmOutcome::Refuse, None) => {
                    // A refusal plays nothing, so there is nothing to confirm and no
                    // `confirm_trigger` field on this event.
                    tracing::info!(
                        rank_path,
                        below_min_plausible,
                        ollama_err = ?ollama_err,
                        query = %name,
                        "on-demand ranked: refused as unknown_entity"
                    );
                }
            }

            verdict
        }
    };

    // Where the three verdicts become three outcomes. Group 4 is the first commit
    // in which they are not all the same thing: `Ambiguous` used to yield its
    // `pick` here (via `into_pick`) and play it.
    //
    // Note what does NOT happen on the `Ambiguous` arm: no `play_chosen`, no
    // `record_bbc_play`, no EQ change. Nothing is played and no playback
    // state moves, because the box has not been told yet
    // which programme it is being asked for.
    //
    // The `tracing::info!` above is unchanged and still reads "candidate
    // selected" on this path. That is deliberate: it records the SELECTION, which
    // did happen, and the NAS alerting rule and dashboards pin its exact shape
    // (task 3.4). Whether the selection was played unconfirmed is carried by
    // `confirm_trigger`, which is why that attribute is emitted on every one of
    // these lines.
    match verdict {
        ResolutionVerdict::Confident(pick) => Ok(ProgrammeResolution::Chosen(pick)),
        ResolutionVerdict::Ambiguous { pick, alternatives } => {
            let offered = offered_shortlist(&pick, &alternatives);
            Ok(ProgrammeResolution::Ask(AskUser {
                query: name.to_string(),
                offered,
            }))
        }
        // The single refusal site: both arms that used to `return Err` here
        // produced the identical `UnknownEntity` message, so collapsing them
        // changed no response body.
        ResolutionVerdict::Nothing => Err(AppError::UnknownEntity {
            tool: tool.to_string(),
            message: format!("No confident match for on-demand query: {name}"),
        }),
    }
}

pub(crate) async fn execute(
    state: &Arc<ServerState>,
    tool: &str,
    name: &str,
    heard_text: Option<String>,
    can_ask: bool,
    selector: Option<EpisodeSelector>,
) -> Result<PlayOutcome, AppError> {
    let cfg = state.config.as_ref();

    // "latest" and an unrecognised token are NOT selectors: they take the
    // plain heard-aware path, byte-identically to a turn with no `episode`
    // argument at all (design D3, and the spec's "a number is not a selector
    // on BBC" row once the classifier has rejected it).
    let selector = selector.filter(|sel| {
        !matches!(
            sel,
            EpisodeSelector::Unrecognised | EpisodeSelector::AbsoluteOrdinal(1)
        )
    });

    let chosen = match resolve_programme(state, tool, name).await? {
        ProgrammeResolution::Chosen(pick) => pick,
        ProgrammeResolution::Ask(ask) => return Ok(PlayOutcome::Ask(ask)),
    };

    // Heard-aware episode selection (`episode-navigation`). Tier 1 only — a
    // Tier 3 pick has no RSS listing and plays exactly as before — and it fails
    // open in every direction: any listing error, empty listing or dry run
    // leaves `plan` as `AsToday`, which is byte-for-byte the previous call.
    let plan = match &selector {
        // A selector runs the stepping planner; `None` back from it means
        // "the listing was unavailable", which fails open onto exactly the
        // no-selector path below.
        Some(sel) => match plan_selected_episode(cfg, &chosen, sel, name, can_ask).await {
            Some(plan) => plan,
            None => plan_episode(cfg, &chosen, name, can_ask).await,
        },
        None => plan_episode(cfg, &chosen, name, can_ask).await,
    };

    let (episode_pid, episode_title, mut resume_from_s, announcement, named) = match plan {
        EpisodePlan::AsToday => (None, None, None, None, false),
        EpisodePlan::Play {
            episode_pid,
            title,
            resume_from_s,
            announcement,
            named,
        } => (
            Some(episode_pid),
            Some(title),
            resume_from_s,
            announcement,
            named,
        ),
        EpisodePlan::Ask(ask) => return Ok(PlayOutcome::AskEpisode(ask)),
        EpisodePlan::Miss(reason) => return Ok(PlayOutcome::EpisodeMiss(reason)),
    };

    let mut envelope = resolve::play_chosen(cfg, &chosen, episode_pid.as_deref())
        .await
        .map_err(|err| map_resolve_error(tool, err))?;
    // Mixed-deploy tolerance: an older resolver's play reply has no identity,
    // but we chose this candidate and this pid ourselves. See
    // `PlaybackEnvelope::backfill_on_demand_identity`.
    envelope.backfill_on_demand_identity(&chosen.programme_id, episode_pid.as_deref());

    // Resume after first-playing, the same absolute seek `restart` issues.
    // A failed seek is never a failed turn: the episode is already playing.
    if let Some(position_s) = resume_from_s {
        if envelope.state == "playing" {
            if let Err(err) = resolve::seek(cfg, position_s, resolve::SeekMode::Absolute).await {
                tracing::warn!(
                    ?err,
                    position_s,
                    episode.seek_failed = true,
                    "episode resume seek failed; playing from the start"
                );
                // The episode is playing from the START, so neither the spoken
                // confirmation nor the envelope may claim a position.
                resume_from_s = None;
            }
        }
    }
    // The episode title is spoken ONLY when resuming (the spec's "Playing More
    // or Less, <title>, from 14 minutes in"); a plain latest play stays
    // "Playing More or Less". Computed after the seek so a failed seek drops
    // the title along with the position that justified it.
    // …unless the episode was NAMED by a selector, in which case the spec
    // requires "Playing <programme>, <title>" whether or not it resumes.
    let episode_title = if named {
        episode_title
    } else {
        resume_from_s.and(episode_title)
    };

    // Ranked on-demand is always BBC on-demand content.
    // The CANONICAL candidate title, not the heard text: this is the label
    // the bare stepping path speaks and re-sends as the candidate title.
    crate::http::record_bbc_play(
        state,
        tool,
        &radiobox_common::types::ContentType::Audio,
        &chosen.title,
        &envelope,
    )
    .await;

    // Best-effort: ranked on-demand is always BBC speech content.
    state
        .apply_content_eq(crate::eq::classify_bbc(
            name,
            crate::server::BbcContentKind::OnDemand,
        ))
        .await;

    let mut result = json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": name,
        "chosen_programme_id": chosen.programme_id,
    });
    // Additive: absent on every turn that did not consult the listing, so the
    // MCP envelope for today's turns is unchanged.
    if let Some(pid) = &episode_pid {
        result["episode_pid"] = json!(pid);
    }
    if let Some(position_s) = resume_from_s {
        result["resume_from_s"] = json!(position_s);
    }
    // The confirmation the voice path should speak, present ONLY when the
    // heard-aware branch changed it. Absent ⇒ the caller speaks today's
    // "Playing <programme>" (and so still hits the canned-WAV table).
    if announcement.is_some() || resume_from_s.is_some() || named {
        result["spoken_confirmation"] = json!(episode_confirmation(
            crate::skills::bbc::audio_label(name),
            episode_title.as_deref(),
            resume_from_s,
            announcement.map(Announcement::sentence),
        ));
    }

    Ok(PlayOutcome::Played(result))
}

#[cfg(test)]
#[path = "on_demand_tests.rs"]
mod tests;
