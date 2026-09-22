//! `/listen` — the voice-turn entry point: multipart ingest → ASR →
//! follow-up resolution → skill routing → response shaping + activation
//! recording. The per-concern seams live in the submodules; this module
//! owns the turn lifecycle (`post_listen`) and the shared Ok/Err handling.
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use radiobox_common::span::{run_with_turn_id, SpanGuard};
use serde_json::json;
use uuid::Uuid;

use crate::confirmation::{dispatch_confirmation, dispatch_confirmation_hinted, speak_error};
use crate::server::ServerState;

use super::errors::{skill_failure_to_app_error, take_skill_failure_tts_diagnostics, AppError};
use super::listening::finalize_listen_error;
use super::{
    attach_follow_up_signal, attach_reprompt_signal, attach_tts_diagnostic, extract_turn_id, ok,
    refused,
};

mod activation;
mod asr;
mod follow_up;
mod ingest;

#[cfg(test)]
mod follow_up_signal_tests;
#[cfg(test)]
mod suppress_no_route_tests;

use self::activation::{intent_via_for_skill, outcome_for_listen, record_listen_activation};
use self::asr::{try_asr_fast_path, AsrOutcome};
use self::follow_up::{resolve_follow_up, FollowUpFlow};
use self::ingest::{parse_listen_multipart, ListenFields};

/// Whether an empty-transcript short-circuit should RE-PROMPT — hold the
/// listen window open and ask the satellite to run its after-boop capture
/// window — rather than end the turn at the boop.
///
/// True only for a WAKE turn whose transcript was the wake phrase ALONE.
/// There, a human demonstrably spoke to the box (window 1 dispatched on the
/// wake word's own trailing decay, `.scratch/archive/boop-then-nothing-listens/01`)
/// and simply hasn't said the command yet, so the boop's "go ahead, I'm
/// listening" promise must be honoured. The other two cases must NOT:
///
/// - `source=follow_up` is one hop by contract — a capture taken inside a
///   window never chains another window.
/// - a non-speech-only transcript ("(beep)") is usually the box hearing its
///   OWN boop, so re-prompting would loop boop → "(beep)" → boop.
fn should_reprompt(source: &str, marker: &str) -> bool {
    source == "wakeword" && marker == "stripped_empty"
}

/// Short-circuits a turn whose ASR transcript carries no dispatchable
/// content: plays the late-boop canned ack, then either RE-PROMPTS (holds
/// the listen window and signals the satellite to open its after-boop
/// capture window — see [`should_reprompt`]) or completes the conversation
/// (state-aware — a prior `UserStopped` is respected). Records a `Success`
/// activation and returns the `stripped_empty` response shape either way.
/// `marker` becomes both the `recv_span` attribute name and the log-line
/// prefix, so the two call sites (wake-phrase-only vs non-speech-only
/// transcripts) are countable separately in Loki while sharing this body.
#[allow(clippy::too_many_arguments)]
async fn short_circuit_empty_turn(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    wav_for_record: Option<Vec<u8>>,
    info: crate::activations::AsrInfo,
    mut recv_span: SpanGuard,
    started_at: Instant,
    wake_confidence_f32: Option<f32>,
    source: &str,
    marker: &'static str,
) -> Response {
    match state.satellite_client.play_canned("boop").await {
        Ok(()) => {}
        // 404 / 503 used to be `Ok(NotAvailable)` and were silently
        // swallowed here. Keep that observable behaviour (boop is a
        // baked canned id; missing it is a build/manifest issue, not a
        // runtime fault) but log at debug for diagnosability.
        Err(
            err @ (crate::satellite_client::SatelliteError::NotFound { .. }
            | crate::satellite_client::SatelliteError::ServiceUnavailable { .. }),
        ) => {
            tracing::debug!(error = %err, marker = %marker, "late-boop canned id unavailable");
        }
        Err(err) => {
            tracing::warn!(error = %err, marker = %marker, "late-boop dispatch failed");
        }
    }
    let reprompt = should_reprompt(source, marker);
    if reprompt {
        // The turn is NOT over: the boop just asked for the command. Hold
        // the listen window — and with it the duck — open across the
        // satellite's after-boop capture window. That window ends the turn:
        // by dispatching what it hears, by `/listening/cancel` when it times
        // out, or (satellite gone/too old to re-prompt) by the listen
        // watchdog. Deferring the `complete` this way keeps it state-aware:
        // a prior `UserStopped` is still respected when it eventually runs.
        tracing::info!(
            marker = %marker,
            "wake.reprompt: holding the listen window open for the after-boop capture"
        );
    } else {
        // State-aware end-of-listen: UserStopped survives the empty-turn
        // short-circuit, so a user who said "Jarvis, stop" earlier does not
        // have audio resurrected by an accidental re-wake.
        state.conversation.complete(state, None).await;
    }
    recv_span.set_attr(marker, true);
    if reprompt {
        recv_span.set_attr("reprompt", true);
    }
    recv_span.end(true);
    record_listen_activation(
        state,
        turn_id,
        wav_for_record,
        Some(info),
        None,
        crate::activations::IntentVia::None,
        None,
        None,
        crate::activations::Outcome::Success,
        started_at,
        None,
        crate::skills::RoutePath::AggregatorFallthrough,
        None,
        false,
        None,
        wake_confidence_f32,
    )
    .await;
    let mut result = json!({"stripped_empty": true});
    if reprompt {
        attach_reprompt_signal(&mut result);
    }
    ok(None, result).into_response()
}

/// Render a pre-router validation failure (bad multipart, missing WAV):
/// end the span, return the spoken validation error, and record an
/// `Error` activation.
async fn validation_failure(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    started_at: Instant,
    recv_span: SpanGuard,
    err_msg: String,
    wake_confidence: Option<f32>,
) -> Response {
    recv_span.end(false);
    let error = AppError::validation(None, err_msg.clone());
    let response = finalize_listen_error(state, error, None, None, true).await;
    record_listen_activation(
        state,
        turn_id,
        Some(Vec::new()),
        None,
        None,
        crate::activations::IntentVia::None,
        None,
        None,
        crate::activations::Outcome::Error,
        started_at,
        Some(err_msg),
        crate::skills::RoutePath::AggregatorFallthrough,
        None,
        false,
        None,
        wake_confidence,
    )
    .await;
    response
}

pub(super) async fn post_listen(
    headers: HeaderMap,
    State(state): State<Arc<ServerState>>,
    mut multipart: Multipart,
) -> Response {
    let (turn_id, origin) = extract_turn_id(&headers);
    run_with_turn_id(turn_id, crate::conversation::with_turn_epoch(async move {
        let started_at = Instant::now();
        let mut recv_span = SpanGuard::start("orchestrator", "orch.recv", turn_id);
        if origin == "self" {
            recv_span.set_attr("turn_id_origin", "self");
        }

        let fields = match parse_listen_multipart(&mut multipart).await {
            Ok(fields) => fields,
            Err(err_msg) => {
                return validation_failure(&state, turn_id, started_at, recv_span, err_msg, None)
                    .await;
            }
        };
        let ListenFields {
            source,
            capture_ms,
            wake_confidence,
            wake_model,
            listen_token,
            epoch_field,
            bytes,
        } = fields;

        // Stamp this turn's epoch into the task-local so every downstream
        // dispatch (canned `/play-canned`, Piper `/speak`) carries the
        // epoch of THIS turn rather than the live (possibly superseded)
        // `Conversation` epoch. `0` when the satellite omitted it.
        // `mut`: a resolved follow-up RUN turn bumps the epoch via
        // `begin_follow_up_turn` and reassigns this so the downstream shared
        // Ok/Err block (mark_turn_outcome, activation) uses the NEW epoch.
        let mut turn_epoch = epoch_field.unwrap_or(0);
        crate::conversation::set_turn_epoch(turn_epoch);
        // Per-conversation tracing: join session_id + epoch to turn_id.
        // Only stamp when the turn is epoch-stamped (>0); `0` is the
        // unstamped CLI/`/say`/old-satellite sentinel and would otherwise
        // pollute epoch-filtered dashboards.
        //
        // `session_id` is the CONVERSATION anchor and `epoch` is the per-turn
        // axis. They are equal on a wake turn (`begin_turn` mints both in
        // lockstep) but DIVERGE on a no-wake follow-up RUN turn:
        // `begin_follow_up_turn` bumps the epoch while reusing the session.
        // The satellite echoes the originating wake turn's epoch on the
        // follow-up `/listen`, so that echoed value IS the session anchor —
        // captured here, immutably, BEFORE any in-handler `begin_follow_up_turn`
        // reassigns `turn_epoch`. The RUN-turn branches re-stamp `epoch` to the
        // bumped value, leaving `session_id` fixed so a clarification round
        // aggregates under ONE session across its two epochs. We use the echoed
        // value rather than reading the LIVE session (which a concurrent wake
        // could already have advanced).
        let session_id = turn_epoch;
        if turn_epoch > 0 {
            recv_span.set_attr("epoch", turn_epoch as i64);
            recv_span.set_attr("session_id", session_id as i64);
        }

        // Parsed once for the activation record; `None` when the satellite
        // omitted the field or sent an unparseable value.
        let wake_confidence_f32 = wake_confidence
            .as_deref()
            .and_then(|s| s.parse::<f32>().ok());

        let bytes = match bytes {
            Some(bytes) => bytes,
            None => {
                return validation_failure(
                    &state,
                    turn_id,
                    started_at,
                    recv_span,
                    "multipart body must include a WAV file".to_string(),
                    wake_confidence_f32,
                )
                .await;
            }
        };

        tracing::info!(
            source = %source,
            capture_ms = %capture_ms.as_deref().unwrap_or("-"),
            wake_confidence = %wake_confidence.as_deref().unwrap_or("-"),
            wake_model = %wake_model.as_deref().unwrap_or("-"),
            wav_bytes = bytes.len(),
            "[listen] processing audio payload"
        );

        // Cheap clone only when capture is on; avoids paying the alloc for hosts
        // that opted out. Bytes are typically ≤400 kB.
        let wav_for_record = state
            .activation_writer
            .enabled()
            .then(|| bytes.clone());

        // ASR: transcribe (or fall back per config). The regex/dispatch
        // decision now lives inside the skills router — each closed-vocab
        // skill's `try_dispatch` runs its regex internally, and the LLM
        // aggregator fallthrough drives the LLM with the transcript text.
        //
        // For `source=wakeword`, the dispatched WAV begins ~1500 ms before
        // wake-detect (see preroll ring buffer in satellite/) so the wake
        // phrase is present in the audio. We strip the wake phrase from
        // the ASR transcript before LLM invocation per the
        // `speech-understanding` capability's wake-phrase-strip requirement.
        // `source=follow_up` gets a conservative strip too — users re-say
        // "hey jarvis" inside the follow-up window and the retained prefix
        // skews the picker (prod incident 2026-07-08, see
        // `.scratch/voice-turn-mixup/01-followup-wake-prefix-not-stripped.md`).
        let (asr_info, utterance) = match try_asr_fast_path(&state, &bytes, turn_id).await {
                AsrOutcome::Transcribed(mut info) => {
                    let raw_transcript = info.transcript.clone();
                    // For source=wakeword, try the fuzzy wake-prefix table
                    // (issue 03) before the configured regex; other sources
                    // (including follow_up) go straight through the regex
                    // dispatch — the fuzzy table never applies to follow-ups
                    // (prod incident 2026-07-08, `.scratch/voice-turn-mixup/01`).
                    let (strip_outcome, fuzzy_removed) = if source == "wakeword" {
                        crate::wake_phrase::strip_wakeword(
                            &raw_transcript,
                            &state.config.wake_phrase_strip_regex,
                        )
                    } else {
                        (
                            crate::wake_phrase::maybe_strip(
                                &source,
                                &raw_transcript,
                                &state.config.wake_phrase_strip_regex,
                            ),
                            None,
                        )
                    };
                    let stripped_fuzzy = fuzzy_removed.is_some();
                    let stripped = {
                        match strip_outcome {
                            crate::wake_phrase::StripOutcome::Stripped(t) => Some(t),
                            crate::wake_phrase::StripOutcome::StrippedEmpty
                                if source == "wakeword"
                                    && crate::courtesy::is_courtesy_phrase(&raw_transcript) =>
                            {
                                // "thank you, jarvis." is a sign-off, not a
                                // user waiting for a prompt — but the
                                // wake-only rule strips it to empty (short
                                // utterance ending in a j-word). Let the
                                // courtesy pre-claim end the turn silently
                                // instead of booping for a command
                                // (`.scratch/archive/courtesy-wake-only-strip/01`).
                                tracing::info!(
                                    raw_transcript = %raw_transcript,
                                    "wake.stripped_empty_courtesy: courtesy phrase wins over the wake-only reprompt"
                                );
                                Some(raw_transcript.clone())
                            }
                            crate::wake_phrase::StripOutcome::StrippedEmpty => {
                                tracing::info!(
                                    raw_transcript = %raw_transcript,
                                    stripped_fuzzy = stripped_fuzzy,
                                    fuzzy_removed = %fuzzy_removed.as_deref().unwrap_or("-"),
                                    "wake.stripped_empty: wake-phrase-only transcript — short-circuiting to late-boop"
                                );
                                return short_circuit_empty_turn(
                                    &state,
                                    turn_id,
                                    wav_for_record,
                                    info,
                                    recv_span,
                                    started_at,
                                    wake_confidence_f32,
                                    &source,
                                    "stripped_empty",
                                )
                                .await;
                            }
                            crate::wake_phrase::StripOutcome::Missed => {
                                // A miss is the NORMAL case for follow_up
                                // (most follow-ups carry no wake prefix) —
                                // only log it for wakeword, where the
                                // phrase was expected in the audio.
                                if source == "wakeword" {
                                    let preview: String =
                                        raw_transcript.chars().take(32).collect();
                                    tracing::debug!(
                                        transcript_preview = %preview,
                                        "wake.strip_miss: regex did not match start of transcript; falling through unstripped"
                                    );
                                }
                                None
                            }
                        }
                    };
                    let final_text = stripped.clone().unwrap_or_else(|| raw_transcript.clone());
                    tracing::info!(
                        source = %source,
                        raw_transcript = %raw_transcript,
                        stripped_transcript = %final_text,
                        stripped = stripped.is_some(),
                        stripped_fuzzy = stripped_fuzzy,
                        fuzzy_removed = %fuzzy_removed.as_deref().unwrap_or("-"),
                        "[listen] post-ASR transcript ready"
                    );
                    match crate::non_speech::scrub(&final_text) {
                        crate::non_speech::Scrubbed::Empty => {
                            // Prod incident 2026-07-08, turn 6ca378f0: Whisper
                            // transcribed the box's own listening boop as
                            // "(beep)"; nothing stopped that from being routed
                            // to a skill. A transcript that is ONLY non-speech
                            // annotations is discarded the same way as a
                            // wake-phrase-only transcript, but under a
                            // distinct marker so it's countable separately.
                            // See `.scratch/voice-turn-mixup/02-non-speech-transcript-routed.md`.
                            tracing::info!(
                                raw_transcript = %raw_transcript,
                                "asr.non_speech_discarded: non-speech-only transcript — short-circuiting to late-boop"
                            );
                            info.transcript = final_text.clone();
                            return short_circuit_empty_turn(
                                &state,
                                turn_id,
                                wav_for_record,
                                info,
                                recv_span,
                                started_at,
                                wake_confidence_f32,
                                &source,
                                "non_speech_discarded",
                            )
                            .await;
                        }
                        crate::non_speech::Scrubbed::Kept(routed_text) => {
                            info.transcript = routed_text.clone();
                            (
                                Some(info),
                                radiobox_voice::Utterance::text(routed_text),
                            )
                        }
                    }
                }
                AsrOutcome::ServeError(response) => {
                    recv_span.end(false);
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        None,
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some("asr unavailable".to_string()),
                        crate::skills::RoutePath::AggregatorFallthrough,
                        None,
                        false,
                        None,
                        wake_confidence_f32,
                    ).await;
                    // Low-frequency error path: Piper synthesis avoids
                    // expanding the canned-ack asset set for a rare failure.
                    speak_error(&state, "Sorry, I couldn't hear you. Please try again in a moment.").await;
                    // ASR-down still must release the listen-window duck,
                    // or the watchdog has to wait 20s before audio
                    // recovers. (Critic-flagged: this path used to lack
                    // any unpause, a latent bug now made observable by
                    // the state machine.)
                    state.conversation.complete(&state, None).await;
                    return response;
                }
                AsrOutcome::FallThroughText(text) => (
                    None,
                    radiobox_voice::Utterance::text(text),
                ),
            };

        let ctx = crate::skills::OrchestratorContext::new(state.clone());

        // --- No-wake follow-up resolution (Group 3 executor) ---
        //
        // A `source=follow_up` reply, captured WITHOUT a wake word while the
        // conversation holds a live `pending` clarification, is resolved by
        // the layered order in `crate::follow_up` rather than the normal
        // claim/picker/aggregator route. `live_follow_up()` reads the
        // clarification + deadline atomically (one lock — no TOCTOU vs a
        // watchdog/barge-in clearing `pending`). `None` ⇒ window closed /
        // expired / superseded ⇒ handle as an ordinary utterance (10.1/10.2).
        let live_follow_up = if source == "follow_up" {
            state.conversation.live_follow_up().await
        } else {
            None
        };

        // For a follow-up RUN (class 2/3) this carries the already-dispatched
        // `RouteResult` to fall through to the shared Ok/Err handling; its
        // `Some`-ness also suppresses opening a SECOND window (one-hop, 3.6).
        let mut follow_up_route: Option<crate::skills::RouteResult> = None;

        if let Some((pending, deadline)) = live_follow_up {
            match resolve_follow_up(
                &state,
                &ctx,
                &utterance.text,
                pending,
                deadline,
                listen_token,
                &mut turn_epoch,
                recv_span,
            )
            .await
            {
                FollowUpFlow::Respond(response) => return response,
                FollowUpFlow::Run { route, recv_span: span } => {
                    follow_up_route = Some(route);
                    recv_span = span;
                }
            }
        }

        // `Some` ⇒ this turn IS a resolved follow-up; suppress chaining a
        // second window from its own outcome (one-hop cap, 3.6).
        let is_follow_up_turn = follow_up_route.is_some();

        let route_result = match follow_up_route {
            Some(rr) => rr,
            None => {
                // Coalesce guard (design Decisions 6 + 8): if this capture is
                // a re-ask of a turn STILL resolving (same normalised
                // utterance), do not start a second turn. `try_coalesce`
                // promotes the in-flight turn's answer to this epoch (so the
                // satellite/orchestrator gates let it through despite this
                // newer wake) and we drop this capture — exactly one response
                // reaches the speaker instead of two overlapping ones, and the
                // still-computing good answer is NOT killed.
                if turn_epoch > 0
                    && state
                        .conversation
                        .try_coalesce(&utterance.text, turn_epoch)
                        .await
                {
                    tracing::info!(
                        turn_epoch,
                        utterance = %utterance.text,
                        "listen.coalesced: re-ask of a still-resolving turn — dropped, in-flight answer promoted"
                    );
                    recv_span.set_attr("coalesced", true);
                    recv_span.end(true);
                    record_listen_activation(
                        &state,
                        turn_id,
                        None,
                        asr_info,
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Success,
                        started_at,
                        None,
                        crate::skills::RoutePath::AggregatorFallthrough,
                        None,
                        false,
                        None,
                        wake_confidence_f32,
                    )
                    .await;
                    // Deliberately do NOT `complete` here. This capture's
                    // `/listening/start` re-ducked audio, but the in-flight
                    // turn we coalesced into still owns the live answer;
                    // completing now would run the implicit unpause and resume
                    // audio UNDER that turn's still-pending answer. The
                    // in-flight turn's own `complete` (or the watchdog)
                    // releases the window once its answer has played.
                    return ok(None, json!({"coalesced": true})).into_response();
                }
                // Mark this turn as resolving so a near-immediate re-ask can
                // coalesce with it rather than superseding it. Only
                // epoch-stamped turns participate in the coalesce protocol; an
                // unstamped (CLI/old-satellite, epoch 0) turn must not write a
                // `Resolving` echo that a later real wake could falsely
                // coalesce into.
                if turn_epoch > 0 {
                    state
                        .conversation
                        .begin_resolving(&utterance.text, turn_epoch)
                        .await;
                }
                state.skill_router.route(&ctx, utterance).await
            }
        };
        let crate::skills::RouteResult {
            skill_id,
            result,
            route_path,
            picker_pick,
            picker_invalid_response,
            picker_kind,
        } = route_result;

        match result {
            Ok(outcome) => {
                recv_span.set_attr("skill", skill_id.to_string());
                recv_span.set_attr("via", outcome.via.as_str().to_string());
                recv_span.set_attr("route_path", route_path.as_str().to_string());
                // A courtesy turn ("thank you") is a terminal non-command:
                // stamp the outcome so the turn audit can COUNT it rather
                // than infer it from the transcript, and so it is never
                // mistaken for a clean command turn. The only Ok-branch
                // outcome attr — every other success stays unstamped.
                if outcome.tool.as_deref() == Some(crate::skills::courtesy::COURTESY_TOOL) {
                    recv_span.set_attr("outcome", crate::skills::courtesy::COURTESY_TOOL);
                }
                let mut result_value = outcome.result;
                // A follow-up-opening outcome carries its spoken prompt in
                // `clarification.prompt_spoken`; the router owns speaking it
                // (the skill returns `confirmation: None`). When a follow-up
                // is requested the prompt IS the turn's utterance, so it
                // replaces — never doubles — the structured confirmation.
                let follow_up = outcome.follow_up;
                debug_assert!(
                    follow_up.is_none() || outcome.confirmation.is_none(),
                    "a follow_up outcome must set confirmation: None — \
                     prompt_spoken is spoken instead, the confirmation is dropped"
                );
                // One-hop cap (3.6): a turn that ITSELF arrived via the
                // follow-up window NEVER opens a second window, even if its
                // outcome would otherwise offer one — `is_follow_up_turn`
                // suppresses it. So we open a window only on an ORIGINAL turn
                // whose outcome requested one.
                let opening_window = !is_follow_up_turn && follow_up.is_some();
                // End-of-listen is state-aware: end_listen routes the
                // resume only on `ListenDucked`, leaving `UserStopped`
                // and `Idle` alone. The `listen_token` from the multipart
                // (when present) provides stale-window protection against
                // back-to-back /listening/start races.
                //
                // When we are OPENING a follow-up window, DON'T end the listen
                // window: hold the listen token + the wake duck open across the
                // spoken prompt and the re-armed no-wake capture (Group 5.1
                // duck-hold — no restore-then-re-duck bump). The resolved
                // reply's own `complete`, a barge-in (`begin_turn`), or the
                // listen-watchdog backstop ends the window; that path
                // (`end_listen_inner`) also closes the follow-up so a held duck
                // can never outlive its window. In every other case (incl. a
                // resolved follow-up turn, which closed its window via
                // `begin_follow_up_turn`) we `complete` to restore the duck.
                if !opening_window {
                    state.conversation.complete(&state, listen_token).await;
                }
                if opening_window {
                    // The clarify prompt IS the turn's utterance; the router
                    // owns speaking it (the skill returns `confirmation: None`),
                    // so it replaces — never doubles — the confirmation.
                    let fu = follow_up.as_ref().expect("opening_window ⇒ Some");
                    let tts = dispatch_confirmation(&state, &fu.clarification.prompt_spoken).await;
                    attach_tts_diagnostic(&mut result_value, tts);
                } else if let Some(confirmation) = outcome.confirmation {
                    // Speak the skill's structured confirmation (canned-WAV-
                    // first with Piper fallback) when present, and attach the
                    // diagnostic to the result envelope. Skills that drive TTS
                    // themselves (now_playing, weather, bbc) set
                    // `confirmation: None` and attach their own tts diagnostic;
                    // this branch only runs for skills that return
                    // `Confirmation::text(...)` on the outcome (e.g.
                    // playback_control's BBC skip refusal, restart refusals,
                    // and live-restart success).
                    let tts = dispatch_confirmation_hinted(&state, &confirmation).await;
                    attach_tts_diagnostic(&mut result_value, tts);
                }
                // Open the no-wake follow-up window on the conversation entity
                // and signal the satellite to re-arm a no-wake capture. The
                // orchestrator keeps its own `Instant` deadline; the satellite
                // gets the duration and localizes its own (cross-clock-safe).
                if opening_window {
                    let fu = follow_up.expect("opening_window ⇒ Some");
                    let deadline = Instant::now() + Duration::from_millis(fu.window_ms);
                    // Epoch-gated: a barge-in that advanced the live epoch
                    // while this turn was resolving supersedes it — the window
                    // is dropped and the satellite is NOT told to re-arm.
                    let opened = state
                        .conversation
                        .open_follow_up(fu.clarification, deadline, turn_epoch)
                        .await;
                    if opened {
                        attach_follow_up_signal(&mut result_value, fu.window_ms);
                    }
                }
                // The answer has now dispatched (under the promoted epoch if a
                // re-ask coalesced into this turn); mark the turn resolved and
                // clear any coalesce promotion so a later capture supersedes
                // rather than coalescing into a finished turn.
                state
                    .conversation
                    .mark_turn_outcome(turn_epoch, crate::conversation::TurnOutcome::Resolved)
                    .await;
                let activation_outcome = outcome_for_listen(StatusCode::OK, &result_value);
                let response = ok(outcome.tool.as_deref(), result_value).into_response();
                recv_span.end(true);
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    Some(skill_id),
                    intent_via_for_skill(outcome.via),
                    outcome.tool,
                    Some(outcome.activation_args),
                    activation_outcome,
                    started_at,
                    None,
                    route_path,
                    picker_pick,
                    picker_invalid_response,
                    picker_kind,
                    wake_confidence_f32,
                ).await;
                response
            }
            Err(failure) => {
                // No-route = the LLM aggregator picked no tool (gemma replied
                // with prose — typically an empty/unintelligible transcript).
                // This is a graceful USER non-event, not an orchestrator fault:
                // we speak the capability-teaching backstop
                // (`help_topics::no_route_teaching()`, gated on a
                // confident-enough wake so accidental wakes stay silent),
                // resume any ducked playback, and return 200 OK with a
                // `no_speech` refused outcome — so the satellite doesn't log a
                // dispatch failure and dashboards don't count it as `internal`.
                let is_no_route = failure
                    .message
                    .to_lowercase()
                    .contains("did not pick any tool");
                if is_no_route {
                    let should_speak = failure.speak_error_on_failure
                        && !suppress_wakeword_no_toolcall_error(
                            &source,
                            &failure,
                            wake_confidence_f32,
                            state.config.no_route_wake_confidence,
                        );
                    let err_msg = failure.message.clone();
                    let (_confirmation_tts, existing_error_tts) =
                        take_skill_failure_tts_diagnostics(&failure);
                    // Speak the teaching backstop (unless a lower layer already
                    // voiced something, or the wake was too weak to speak).
                    // Mirrors the tts slot `voice_error_response_with_policy`
                    // would have populated.
                    //
                    // `.scratch/voice-help/04-no-route-teaching-backstop.md`:
                    // the old apology ("Sorry, I didn't get that.") sounded
                    // like a mishearing, so users repeated themselves louder.
                    // An off-menu request instead hears what IS on the menu —
                    // wording composed from the authored voice-help categories
                    // (one source of truth), still via `speak_error` (no new
                    // canned asset).
                    let (apology_tts, no_route_response) = match existing_error_tts {
                        // A lower layer already voiced its own wording; the
                        // backstop does not speak over it.
                        Some(tts) => (Some(tts), "skill_voiced"),
                        None if should_speak => (
                            speak_error(
                                &state,
                                &radiobox_common::help_topics::no_route_teaching(),
                            )
                            .await,
                            "teaching",
                        ),
                        None => (None, "silent"),
                    };
                    let mut result_value = json!({ "state": "no_speech" });
                    attach_tts_diagnostic(&mut result_value, apology_tts);
                    recv_span.set_attr("outcome", "no_speech");
                    recv_span.set_attr("route_path", route_path.as_str().to_string());
                    // Keep the no-route outcomes distinguishable for the
                    // wake-confidence analytics that used to key off the spoken
                    // apology (issue 04 gate): teaching / silent / skill_voiced.
                    recv_span.set_attr("no_route_response", no_route_response);
                    recv_span.end(true);
                    // Resume any ducked playback (state-aware: only a
                    // `ListenDucked` window resumes), mirroring the prior
                    // `finalize_listen_error` → `complete(None)` path.
                    state.conversation.complete(&state, None).await;
                    state
                        .conversation
                        .mark_turn_outcome(
                            turn_epoch,
                            crate::conversation::TurnOutcome::Resolved,
                        )
                        .await;
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        asr_info,
                        Some(skill_id),
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Refused,
                        started_at,
                        Some(err_msg),
                        route_path,
                        picker_pick,
                        picker_invalid_response,
                        picker_kind,
                        wake_confidence_f32,
                    )
                    .await;
                    return refused(result_value).into_response();
                }
                // Real error (resolver/playback/validation/etc.): keep the
                // generic spoken-error policy and HTTP error status unchanged.
                let should_speak = failure.speak_error_on_failure;
                let err_msg = failure.message.clone();
                let (confirmation_tts, existing_error_tts) =
                    take_skill_failure_tts_diagnostics(&failure);
                let generic_should_speak = should_speak;
                let app_error = skill_failure_to_app_error(failure);
                recv_span.set_attr("outcome", app_error.kind().to_string());
                recv_span.set_attr("route_path", route_path.as_str().to_string());
                recv_span.end(false);
                let response = finalize_listen_error(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    generic_should_speak,
                )
                .await;
                state
                    .conversation
                    .mark_turn_outcome(turn_epoch, crate::conversation::TurnOutcome::Failed)
                    .await;
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    Some(skill_id),
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg),
                    route_path,
                    picker_pick,
                    picker_invalid_response,
                    picker_kind,
                    wake_confidence_f32,
                ).await;
                response
            }
        }
    }))
    .await
}

/// Confidence-gated suppression for the wakeword no-route error path.
///
/// When the LLM produced no tool call (gemma replied with prose — message
/// carries the "did not pick any tool" marker) on a `source=wakeword` turn,
/// we used to *always* swallow the apology so accidental wakes (kitchen
/// chatter, the radio) stay quiet. That also silenced genuine misses.
///
/// We now suppress only when the wake was *not confident enough*: a present
/// `wake_confidence` below `threshold`. A confident wake (≥ threshold), an
/// absent confidence (CLI / push-to-talk, or an older satellite that omits
/// the field — fail-open), or any non-wakeword source all speak. Failures
/// without the no-route marker (real errors) are never suppressed here.
///
/// Returns `true` to stay silent, `false` to speak.
fn suppress_wakeword_no_toolcall_error(
    source: &str,
    failure: &radiobox_voice::SkillFailure,
    wake_confidence: Option<f32>,
    threshold: f32,
) -> bool {
    source == "wakeword"
        && failure
            .message
            .to_lowercase()
            .contains("did not pick any tool")
        && wake_confidence.is_some_and(|c| c < threshold)
}
