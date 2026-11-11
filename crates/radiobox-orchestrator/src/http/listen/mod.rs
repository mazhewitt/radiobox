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
mod turn_decision;

#[cfg(test)]
mod follow_up_signal_tests;
#[cfg(test)]
mod suppress_no_route_tests;
#[cfg(test)]
mod turn_decision_tests;

use self::activation::{intent_via_for_skill, outcome_for_listen, record_listen_activation};
use self::asr::{try_asr_fast_path, AsrOutcome};
use self::follow_up::{resolve_follow_up, FollowUpFlow};
use self::ingest::{parse_listen_multipart, ListenFields};
use self::turn_decision::{
    decide_no_route_response, decide_non_speech, decide_ok_plan, decide_strip, is_no_route_message,
    should_reprompt, turn_ending, EndListen, NoRouteResponse, NonSpeechDecision, OkSpeech,
    StripDecision, TurnEndingKind, INVENTED_TRANSCRIPT_DISCARDED,
};

/// Enact a [`turn_ending`]'s `end_listen`: `WithToken` / `Untokened`
/// `complete` the conversation here; `ByErrorFinalizer` (the finalizer
/// completes) and `Deferred` do nothing.
async fn end_listen(
    state: &Arc<ServerState>,
    end: EndListen,
    listen_token: Option<crate::conversation::ListenToken>,
) {
    match end {
        EndListen::WithToken => state.conversation.complete(state, listen_token).await,
        EndListen::Untokened => state.conversation.complete(state, None).await,
        EndListen::ByErrorFinalizer | EndListen::Deferred => {}
    }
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
    let ending = turn_ending(TurnEndingKind::EmptyShortCircuit { reprompt });
    debug_assert!(ending.mark.is_none(), "no epoch bookkeeping here");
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
    }
    // State-aware end-of-listen (not on a re-prompt): UserStopped survives
    // the empty-turn short-circuit, so a user who said "Jarvis, stop"
    // earlier does not have audio resurrected by an accidental re-wake.
    end_listen(state, ending.end_listen, None).await;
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
        ending.activation,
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
    let ending = turn_ending(TurnEndingKind::ValidationFailure);
    debug_assert!(ending.mark.is_none(), "no epoch bookkeeping here");
    debug_assert_eq!(ending.end_listen, EndListen::ByErrorFinalizer);
    recv_span.end(false);
    // `finalize_listen_error` ends the listen window (`EndListen::ByErrorFinalizer`).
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
        ending.activation,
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

        // Whole-capture duration for the invented-transcript rate check
        // (`.scratch/bbc-resume-after-pause/04`), measured from the WAV
        // itself: `capture_ms` is the satellite's configured window cap,
        // not the captured length.
        let audio_ms = crate::non_speech::wav_duration_ms(&bytes);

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
                        match decide_strip(&source, &raw_transcript, strip_outcome) {
                            StripDecision::Stripped(t) => Some(t),
                            StripDecision::CourtesyKeepRaw => {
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
                            StripDecision::ShortCircuit { marker } => {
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
                                    marker,
                                )
                                .await;
                            }
                            StripDecision::Unstripped => {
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
                    match decide_non_speech(&final_text, audio_ms) {
                        NonSpeechDecision::ShortCircuit {
                            marker: INVENTED_TRANSCRIPT_DISCARDED,
                            reason,
                        } => {
                            // `.scratch/bbc-resume-after-pause/04`: Whisper
                            // looped/invented a transcript from a near-silent
                            // capture and it started Spotify over a BBC
                            // programme. Same path as `(beep)`, own marker.
                            let reason = reason.unwrap_or("-");
                            tracing::info!(
                                reason = %reason,
                                raw_transcript = %raw_transcript,
                                "asr.invented_transcript_discarded: invented transcript — short-circuiting to late-boop"
                            );
                            recv_span.set_attr("invented_reason", reason);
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
                                INVENTED_TRANSCRIPT_DISCARDED,
                            )
                            .await;
                        }
                        NonSpeechDecision::ShortCircuit { marker, .. } => {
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
                                marker,
                            )
                            .await;
                        }
                        NonSpeechDecision::Route(routed_text) => {
                            info.transcript = routed_text.clone();
                            (
                                Some(info),
                                radiobox_voice::Utterance::text(routed_text),
                            )
                        }
                    }
                }
                AsrOutcome::ServeError(response) => {
                    let ending = turn_ending(TurnEndingKind::AsrUnavailable);
                    debug_assert!(ending.mark.is_none(), "no epoch bookkeeping here");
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
                        ending.activation,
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
                    end_listen(&state, ending.end_listen, listen_token).await;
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
                    // `EndListen::Deferred` — see below.
                    let ending = turn_ending(TurnEndingKind::Coalesced);
                    debug_assert!(ending.mark.is_none(), "no epoch bookkeeping here");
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
                        ending.activation,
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
                    end_listen(&state, ending.end_listen, listen_token).await;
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
                let plan = decide_ok_plan(
                    is_follow_up_turn,
                    outcome.follow_up.is_some(),
                    outcome.confirmation.is_some(),
                    outcome.tool.as_deref() == Some(crate::skills::courtesy::COURTESY_TOOL),
                );
                if let Some(outcome_attr) = plan.outcome_attr {
                    recv_span.set_attr("outcome", outcome_attr);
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
                let opening_window = plan.opening_window;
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
                let ending = turn_ending(TurnEndingKind::Ok {
                    complete_listen: plan.complete_listen,
                    activation: outcome_for_listen(StatusCode::OK, &result_value),
                });
                end_listen(&state, ending.end_listen, listen_token).await;
                if plan.speak == OkSpeech::FollowUpPrompt {
                    // The clarify prompt IS the turn's utterance; the router
                    // owns speaking it (the skill returns `confirmation: None`),
                    // so it replaces — never doubles — the confirmation.
                    let fu = follow_up.as_ref().expect("FollowUpPrompt ⇒ Some");
                    let tts = dispatch_confirmation(&state, &fu.clarification.prompt_spoken).await;
                    attach_tts_diagnostic(&mut result_value, tts);
                } else if let (OkSpeech::Confirmation, Some(confirmation)) =
                    (plan.speak, outcome.confirmation)
                {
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
                if let Some(mark) = ending.mark {
                    state.conversation.mark_turn_outcome(turn_epoch, mark).await;
                }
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
                    ending.activation,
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
                if is_no_route_message(&failure.message) {
                    let ending = turn_ending(TurnEndingKind::NoRoute);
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
                    let no_route_response =
                        decide_no_route_response(existing_error_tts.is_some(), should_speak);
                    let apology_tts = match no_route_response {
                        // A lower layer already voiced its own wording; the
                        // backstop does not speak over it.
                        NoRouteResponse::SkillVoiced => existing_error_tts,
                        NoRouteResponse::Teaching => {
                            speak_error(
                                &state,
                                &radiobox_common::help_topics::no_route_teaching(),
                            )
                            .await
                        }
                        NoRouteResponse::Silent => None,
                    };
                    let mut result_value = json!({ "state": "no_speech" });
                    attach_tts_diagnostic(&mut result_value, apology_tts);
                    recv_span.set_attr("outcome", "no_speech");
                    recv_span.set_attr("route_path", route_path.as_str().to_string());
                    // Keep the no-route outcomes distinguishable for the
                    // wake-confidence analytics that used to key off the spoken
                    // apology (issue 04 gate): teaching / silent / skill_voiced.
                    recv_span.set_attr("no_route_response", no_route_response.label());
                    recv_span.end(true);
                    // Resume any ducked playback (state-aware: only a
                    // `ListenDucked` window resumes), mirroring the prior
                    // `finalize_listen_error` → `complete(None)` path.
                    end_listen(&state, ending.end_listen, listen_token).await;
                    if let Some(mark) = ending.mark {
                        state.conversation.mark_turn_outcome(turn_epoch, mark).await;
                    }
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        asr_info,
                        Some(skill_id),
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        ending.activation,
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
                // `finalize_listen_error` ends the listen window
                // (`EndListen::ByErrorFinalizer`).
                let ending = turn_ending(TurnEndingKind::Error);
                debug_assert_eq!(ending.end_listen, EndListen::ByErrorFinalizer);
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
                if let Some(mark) = ending.mark {
                    state.conversation.mark_turn_outcome(turn_epoch, mark).await;
                }
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    Some(skill_id),
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    ending.activation,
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
        && is_no_route_message(&failure.message)
        && wake_confidence.is_some_and(|c| c < threshold)
}
