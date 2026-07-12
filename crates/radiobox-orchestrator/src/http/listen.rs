use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use radiobox_asr_client::AsrClientError;
use radiobox_common::span::{run_with_turn_id, SpanGuard};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AsrFallback;
use crate::confirmation::{dispatch_confirmation, dispatch_confirmation_hinted, speak_error};
use crate::follow_up::FollowUpDecider;
use crate::server::ServerState;

use super::errors::{skill_failure_to_app_error, take_skill_failure_tts_diagnostics, AppError};
use super::listening::finalize_listen_error;
use super::{attach_follow_up_signal, attach_tts_diagnostic, extract_turn_id, ok, refused};

/// Short diagnostic label for a resolved [`crate::follow_up::FollowUpAction`].
fn follow_up_action_label(action: &crate::follow_up::FollowUpAction) -> &'static str {
    use crate::follow_up::FollowUpAction::*;
    match action {
        Stop => "stop",
        Dismiss => "dismiss",
        RunAnswer { .. } => "run_answer",
        RunCommand { .. } => "run_command",
        Discard => "discard",
    }
}

/// Short-circuits a turn whose ASR transcript carries no dispatchable
/// content: plays the late-boop canned ack, completes the conversation
/// (state-aware — a prior `UserStopped` is respected), records a
/// `Success` activation, and returns the `stripped_empty` response shape.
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
    // State-aware end-of-listen: UserStopped survives the empty-turn
    // short-circuit, so a user who said "Jarvis, stop" earlier does not
    // have audio resurrected by an accidental re-wake.
    state.conversation.complete(state, None).await;
    recv_span.set_attr(marker, true);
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
    ok(None, json!({"stripped_empty": true})).into_response()
}

/// A discarded follow-up capture (cross-talk / unparseable / unroutable
/// command): the window stays OPEN until its `deadline`, the duck stays held
/// (no `complete`), and the round is NOT consumed. The response keeps
/// `expecting_followup` set so the satellite re-arms for the REMAINING
/// window. If the deadline has ALREADY passed (the decider/picker call ate
/// the remaining window), close the window and restore the duck instead of
/// telling the satellite to re-arm for ~0 ms. (Detailed activation recording
/// for this path lands with Group 7.2 observability.)
async fn follow_up_keep_listening(
    state: &Arc<ServerState>,
    deadline: Instant,
    listen_token: Option<u64>,
    mut recv_span: SpanGuard,
) -> Response {
    let now = Instant::now();
    if deadline <= now {
        // Window expired while we were resolving — close + restore, no re-arm.
        state.conversation.close_follow_up().await;
        state.conversation.complete(state, listen_token).await;
        recv_span.set_attr("follow_up", "expired".to_string());
        recv_span.end(true);
        return ok(None, json!({"follow_up": "expired"})).into_response();
    }
    let remaining_ms = (deadline - now).as_millis() as u64;
    let mut value = json!({"follow_up": "discarded"});
    super::attach_follow_up_signal(&mut value, remaining_ms);
    recv_span.set_attr("follow_up", "kept_listening".to_string());
    recv_span.end(true);
    ok(None, value).into_response()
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

        let mut source = "cli".to_string();
        let mut capture_ms: Option<String> = None;
        let mut wake_confidence: Option<String> = None;
        let mut wake_model: Option<String> = None;
        let mut listen_token: Option<u64> = None;
        let mut epoch_field: Option<u64> = None;
        let mut bytes = None;
        loop {
            let field = match multipart.next_field().await {
                Ok(Some(field)) => field,
                Ok(None) => break,
                Err(err) => {
                    recv_span.end(false);
                    let err_msg = err.to_string();
                    let error = AppError::validation(None, err_msg.clone());
                    let response =
                        finalize_listen_error(&state, error, None, None, true).await;
                    record_listen_activation(
                        &state,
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
                        None,
                    ).await;
                    return response;
                }
            };
            let field_name = field.name().map(ToString::to_string);
            let data = match field.bytes().await {
                Ok(data) => data,
                Err(err) => {
                    recv_span.end(false);
                    let err_msg = err.to_string();
                    let error = AppError::validation(None, err_msg.clone());
                    let response =
                        finalize_listen_error(&state, error, None, None, true).await;
                    record_listen_activation(
                        &state,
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
                        None,
                    ).await;
                    return response;
                }
            };
            match field_name.as_deref() {
                Some("file") => bytes = Some(data.to_vec()),
                Some("source") => source = String::from_utf8_lossy(&data).trim().to_string(),
                Some("capture_ms") => {
                    capture_ms = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                Some("wake_confidence") => {
                    wake_confidence = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                Some("wake_model") => {
                    wake_model = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                Some("listen_token") => {
                    // Optional — echoed back from the /listening/start
                    // response. When present, end_listen uses it to
                    // ignore stale-window races. Older satellite builds
                    // omit it; end_listen(None) matches the current
                    // window for backwards compatibility.
                    listen_token = String::from_utf8_lossy(&data).trim().parse().ok();
                }
                Some("epoch") => {
                    // Optional — the per-turn epoch echoed up from the
                    // satellite (minted at /listening/start). This turn
                    // carries it to every dispatch so a superseded turn's
                    // canned playback is gated at the satellite and its
                    // Piper prose is skipped at the orchestrator. Absent
                    // (old satellite) → `0` → unstamped, never gated.
                    epoch_field = String::from_utf8_lossy(&data).trim().parse().ok();
                }
                _ => {}
            }
        }

        if source.is_empty() {
            source = "cli".to_string();
        }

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
                recv_span.end(false);
                let err_msg = "multipart body must include a WAV file";
                let error = AppError::validation(None, err_msg);
                let response =
                    finalize_listen_error(&state, error, None, None, true).await;
                record_listen_activation(
                    &state,
                    turn_id,
                    Some(Vec::new()),
                    None,
                    None,
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg.to_string()),
                    crate::skills::RoutePath::AggregatorFallthrough,
                    None,
                    false,
                    None,
                    wake_confidence_f32,
                ).await;
                return response;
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
                    let stripped = {
                        match crate::wake_phrase::maybe_strip(
                            &source,
                            &raw_transcript,
                            &state.config.wake_phrase_strip_regex,
                        ) {
                            crate::wake_phrase::StripOutcome::Stripped(t) => Some(t),
                            crate::wake_phrase::StripOutcome::StrippedEmpty => {
                                tracing::info!(
                                    raw_transcript = %raw_transcript,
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
            let pre = crate::follow_up::precheck(&utterance.text);
            let decision = match pre {
                crate::follow_up::PreCheck::Continue => {
                    let decider = crate::follow_up::GemmaDecider {
                        voice_config: (*state.voice_config).clone(),
                    };
                    decider.decide(&pending, &utterance.text).await
                }
                // Stop / Dismissal short-circuit before the decider; the
                // value here is ignored by `classify`.
                _ => Ok(crate::follow_up::FollowUpDecision::Unrelated),
            };
            let action = crate::follow_up::classify(&pending, &utterance.text, pre, decision);
            recv_span.set_attr("source", "follow_up".to_string());
            recv_span.set_attr("follow_up_action", follow_up_action_label(&action).to_string());
            // Join the outstanding clarification's shape to the trace so a
            // follow-up turn is attributable to the question it answers.
            recv_span.set_attr("pending_kind", pending.kind.as_str());
            recv_span.set_attr("rounds_used", pending.rounds_used as i64);
            // Re-dispatch of a follow-up reply runs under a context flagged
            // `is_follow_up` so a skill won't offer a SECOND window (one-hop):
            // a second recoverable failure returns its terminal error.
            let mut ctx_fu = ctx.clone();
            ctx_fu.is_follow_up = true;

            match action {
                crate::follow_up::FollowUpAction::Stop => {
                    // Source-independent stop: the ducked prior playback stays
                    // stopped (UserStopped ⇒ `complete` skips the resume), and
                    // the window closes. NOT a dismissal — playback is killed.
                    state.conversation.note_user_stopped().await;
                    state.conversation.close_follow_up().await;
                    state.conversation.complete(&state, listen_token).await;
                    recv_span.end(true);
                    return ok(None, json!({"follow_up": "stopped"})).into_response();
                }
                crate::follow_up::FollowUpAction::Dismiss => {
                    // Brief ack so the user knows they were heard (distinct
                    // from a silent timeout), close the window, and restore
                    // the ducked playback (`complete` resumes on ListenDucked).
                    dispatch_confirmation(&state, "Okay.").await;
                    state.conversation.close_follow_up().await;
                    state.conversation.complete(&state, listen_token).await;
                    recv_span.end(true);
                    return ok(None, json!({"follow_up": "dismissed"})).into_response();
                }
                crate::follow_up::FollowUpAction::Discard => {
                    // Cross-talk / unparseable / unrelated: keep the window
                    // open until its deadline (do NOT close, do NOT consume
                    // the round, hold the duck). Tell the satellite to keep
                    // listening for the REMAINING window.
                    return follow_up_keep_listening(&state, deadline, listen_token, recv_span)
                        .await;
                }
                crate::follow_up::FollowUpAction::RunAnswer { skill, candidate } => {
                    // Class 3: re-enter the originating skill with the chosen
                    // candidate as a new SAME-session turn (epoch++). Reassign
                    // `turn_epoch` and record a `Resolving` echo so the shared
                    // Ok/Err block marks the outcome on the RIGHT (new) epoch.
                    let new_epoch = state.conversation.begin_follow_up_turn().await;
                    crate::conversation::set_turn_epoch(new_epoch);
                    turn_epoch = new_epoch;
                    // Same session, advanced epoch: re-stamp so the span shows
                    // the RUN turn's epoch while `session_id` stays the anchor.
                    recv_span.set_attr("epoch", new_epoch as i64);
                    state
                        .conversation
                        .begin_resolving(&candidate.label, new_epoch)
                        .await;
                    match state
                        .skill_router
                        .dispatch_to_skill(
                            &ctx_fu,
                            &skill,
                            radiobox_voice::Utterance::text(candidate.label.clone()),
                        )
                        .await
                    {
                        Some(rr) => follow_up_route = Some(rr),
                        // Originating skill vanished — restore the duck (the
                        // window is already closed by begin_follow_up_turn) and
                        // return to wake-listening rather than holding the duck.
                        None => {
                            tracing::warn!(
                                skill = %skill,
                                "follow_up.run_answer: originating skill not registered — discarding"
                            );
                            state
                                .conversation
                                .mark_turn_outcome(
                                    new_epoch,
                                    crate::conversation::TurnOutcome::Failed,
                                )
                                .await;
                            state.conversation.complete(&state, listen_token).await;
                            recv_span.end(true);
                            return ok(None, json!({"follow_up": "discarded"})).into_response();
                        }
                    }
                }
                crate::follow_up::FollowUpAction::RunCommand { utterance: cmd } => {
                    // Class 2: route the raw utterance through the picker ONLY
                    // (no aggregator net). Picker-confident-or-discard.
                    let routed = state
                        .skill_router
                        .route_picker_only(&ctx_fu, radiobox_voice::Utterance::text(cmd.clone()))
                        .await;
                    let arm = crate::follow_up::decide_command_arm(
                        routed.is_some(),
                        routed.as_ref().map(|rr| rr.result.is_ok()).unwrap_or(false),
                    );
                    match arm {
                        crate::follow_up::CommandArmAction::Run => {
                            let new_epoch = state.conversation.begin_follow_up_turn().await;
                            crate::conversation::set_turn_epoch(new_epoch);
                            turn_epoch = new_epoch;
                            // Same session, advanced epoch: re-stamp the span's
                            // epoch; `session_id` stays the conversation anchor.
                            recv_span.set_attr("epoch", new_epoch as i64);
                            state.conversation.begin_resolving(&cmd, new_epoch).await;
                            follow_up_route = Some(routed.expect("Run ⇒ routed is Some"));
                        }
                        crate::follow_up::CommandArmAction::Discard => {
                            // Could not confidently route — keep listening
                            // (window stays open, round NOT consumed).
                            return follow_up_keep_listening(
                                &state,
                                deadline,
                                listen_token,
                                recv_span,
                            )
                            .await;
                        }
                    }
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
                // we speak a gentle apology ("Sorry, I didn't get that.", gated
                // on a confident-enough wake so accidental wakes stay silent),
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
                    // Speak the apology (unless a lower layer already voiced one,
                    // or the wake was too weak to speak). Mirrors the tts slot
                    // `voice_error_response_with_policy` would have populated.
                    let apology_tts = match existing_error_tts {
                        Some(tts) => Some(tts),
                        None if should_speak => {
                            speak_error(&state, "Sorry, I didn't get that.").await
                        }
                        None => None,
                    };
                    let mut result_value = json!({ "state": "no_speech" });
                    attach_tts_diagnostic(&mut result_value, apology_tts);
                    recv_span.set_attr("outcome", "no_speech");
                    recv_span.set_attr("route_path", route_path.as_str().to_string());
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

fn intent_via_for_skill(via: radiobox_voice::IntentVia) -> crate::activations::IntentVia {
    use radiobox_voice::IntentVia as V;
    match via {
        V::Regex => crate::activations::IntentVia::Regex,
        V::Llm => crate::activations::IntentVia::Llm,
        V::None => crate::activations::IntentVia::None,
    }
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

fn outcome_for_status(status: StatusCode) -> crate::activations::Outcome {
    if status.is_success() {
        crate::activations::Outcome::Success
    } else {
        crate::activations::Outcome::Error
    }
}

/// Treat refused turns (e.g. maths fallback-template, unsupported-unit) as
/// `Outcome::Refused` for activations even though the HTTP response is 200 OK.
/// A turn is refused when the skill produced a spoken response but no
/// successful command — surfaced via `result.state` in `{fallback_template,
/// unsupported_unit, unsupported_ingredient, evaluation_failed}`. The HTTP
/// status alone can't distinguish refused from success.
fn outcome_for_listen(
    status: StatusCode,
    result: &serde_json::Value,
) -> crate::activations::Outcome {
    if status.is_success() {
        match result.get("state").and_then(|v| v.as_str()) {
            Some(
                "fallback_template"
                | "unsupported_unit"
                | "unsupported_ingredient"
                | "evaluation_failed",
            ) => crate::activations::Outcome::Refused,
            _ => crate::activations::Outcome::Success,
        }
    } else {
        crate::activations::Outcome::Error
    }
}

/// Build and submit an activation event. Fire-and-forget. No-op when the
/// writer is disabled or `wav` is `None` (e.g. capture opted out).
///
/// `skill` is the kebab-case id of the dispatching skill (e.g. `"timer"`,
/// `"playback-control"`, `"bbc"`). `None` is only used for pre-router
/// errors like multipart validation failures.
#[allow(clippy::too_many_arguments)]
async fn record_listen_activation(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    wav: Option<Vec<u8>>,
    asr: Option<crate::activations::AsrInfo>,
    skill: Option<&'static str>,
    via: crate::activations::IntentVia,
    command: Option<String>,
    args: Option<Value>,
    outcome: crate::activations::Outcome,
    started_at: Instant,
    error: Option<String>,
    route_path: crate::skills::RoutePath,
    picker_pick: Option<String>,
    picker_invalid_response: bool,
    picker_kind: Option<crate::skills::PickerMechanism>,
    wake_confidence: Option<f32>,
) {
    if !state.activation_writer.enabled() {
        return;
    }
    let wav = match wav {
        Some(w) => w,
        None => return,
    };
    let current_provider = *state.current_provider.read().await;
    let event = crate::activations::ActivationEvent {
        turn_id,
        recorded_at: chrono::Utc::now(),
        wake_confidence,
        wav,
        asr,
        intent: crate::activations::IntentInfo {
            skill: skill.unwrap_or("monolithic").to_string(),
            via,
            command,
            args,
        },
        outcome,
        total_ms: started_at.elapsed().as_millis() as u64,
        error,
        route_path,
        picker_pick,
        picker_invalid_response,
        picker_kind,
        current_provider,
    };
    state.activation_writer.record(event);
}

/// Outcome of the ASR step. The router (in `post_listen`) walks the skills
/// on the transcript text — the regex/LLM split lives inside each skill's
/// `try_dispatch`. ASR's job here is just to get a transcript (or decide
/// the fallback shape when transcription fails).
enum AsrOutcome {
    /// ASR succeeded — the transcript drives routing.
    Transcribed(crate::activations::AsrInfo),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=gemma_text` — route with a
    /// placeholder text.
    FallThroughText(String),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=error` — return this 5xx.
    ServeError(Response),
}

/// Run ASR + regex pre-parser. Emits `voice.asr` and `voice.regex_match` spans
/// per the latency-observability delta.
async fn try_asr_fast_path(state: &Arc<ServerState>, wav: &[u8], turn_id: Uuid) -> AsrOutcome {
    let cfg = &state.config;
    let mut asr_span = SpanGuard::start("orchestrator", "voice.asr", turn_id);
    asr_span.set_attr("url", cfg.asr_url.clone());
    asr_span.set_attr("timeout_ms", cfg.asr_timeout_ms as i64);

    let resp = state
        .asr
        .transcribe(wav, &turn_id.to_string(), cfg.asr_timeout_ms)
        .await;

    let asr_info = match resp {
        Ok(r) => {
            asr_span.set_attr("transcript_len", r.transcript.len() as i64);
            asr_span.set_attr("dur_ms_server", r.dur_ms as i64);
            asr_span.set_attr("model_id", r.model_id.clone());
            asr_span.end(true);
            crate::activations::AsrInfo {
                engine: r.model_id,
                transcript: r.transcript.trim().to_lowercase(),
                dur_ms_server: r.dur_ms as u32,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "[listen] ASR fast-path failed");
            asr_span.set_attr("error", err.to_string());
            asr_span.end(false);
            return outcome_for_asr_error(cfg.asr_fallback, &err);
        }
    };
    AsrOutcome::Transcribed(asr_info)
}

/// Pure mapping from `RADIOBOX_ASR_FALLBACK` config to the dispatch outcome
/// when the ASR call itself failed (gRPC unreachable, timeout, server error).
/// Extracted so tests can lock the wiring without spinning up a server.
fn outcome_for_asr_error(fallback: AsrFallback, err: &AsrClientError) -> AsrOutcome {
    match fallback {
        AsrFallback::GemmaText => {
            AsrOutcome::FallThroughText("audio transcription unavailable".to_string())
        }
        AsrFallback::Error => AsrOutcome::ServeError(
            AppError::Internal {
                tool: None,
                message: format!("ASR unavailable: {err}"),
            }
            .into_response(),
        ),
    }
}

#[cfg(test)]
mod asr_fast_path_tests {
    //! Lock the ASR failure-fallback wiring. The regex/dispatch coverage
    //! that used to live here moved into the per-skill modules (each
    //! skill's `try_dispatch` is the regex surface now); this module
    //! retains only the ASR-error → AsrOutcome mapping that's the
    //! orchestrator's concern.
    use super::*;

    #[test]
    fn asr_failure_with_gemma_text_emits_placeholder_text() {
        let err = AsrClientError::Unavailable {
            url: "http://127.0.0.1:8645".to_string(),
            message: "connection refused".to_string(),
        };
        let outcome = outcome_for_asr_error(AsrFallback::GemmaText, &err);
        match outcome {
            AsrOutcome::FallThroughText(t) => {
                assert!(t.contains("transcription unavailable"));
            }
            other => panic!("expected FallThroughText, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn asr_failure_with_error_fallback_returns_serve_error() {
        let err = AsrClientError::Timeout { timeout_ms: 500 };
        let outcome = outcome_for_asr_error(AsrFallback::Error, &err);
        match outcome {
            AsrOutcome::ServeError(resp) => {
                assert!(resp.status().is_server_error());
            }
            other => panic!("expected ServeError, got: {}", outcome_kind(&other)),
        }
    }

    fn outcome_kind(o: &AsrOutcome) -> &'static str {
        match o {
            AsrOutcome::Transcribed(_) => "Transcribed",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }
}

#[cfg(test)]
mod suppress_no_route_tests {
    //! `audible-no-route-feedback`: the wakeword no-route apology fires only
    //! on a confident-enough wake. This locks the `source × wake_confidence ×
    //! threshold → suppress?` table for `suppress_wakeword_no_toolcall_error`.
    //! `true` = stay silent; `false` = speak the apology.
    use super::*;
    use radiobox_voice::{SkillFailure, SkillFailureKind};

    const THRESHOLD: f32 = 0.80;

    /// A `NoToolCall` failure carries the "did not pick any tool" marker.
    fn no_toolcall_failure() -> SkillFailure {
        SkillFailure::new(
            SkillFailureKind::Internal,
            "model did not pick any tool — it replied with prose".to_string(),
        )
    }

    /// A genuine error (e.g. resolver down) without the no-route marker.
    fn other_failure() -> SkillFailure {
        SkillFailure::new(
            SkillFailureKind::ResolverUnreachable,
            "resolver unreachable".to_string(),
        )
    }

    #[test]
    fn confident_wakeword_miss_speaks() {
        // 0.92 ≥ 0.80 → not suppressed → speaks.
        assert!(!suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            Some(0.92),
            THRESHOLD,
        ));
    }

    #[test]
    fn low_confidence_wakeword_miss_stays_silent() {
        // 0.55 < 0.80 → suppressed → silent.
        assert!(suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            Some(0.55),
            THRESHOLD,
        ));
    }

    #[test]
    fn missing_confidence_fails_open() {
        // None → not suppressed → speaks (fail-open).
        assert!(!suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            None,
            THRESHOLD,
        ));
    }

    #[test]
    fn non_wakeword_source_always_speaks() {
        // Even a tiny confidence on a non-wakeword source speaks.
        assert!(!suppress_wakeword_no_toolcall_error(
            "cli",
            &no_toolcall_failure(),
            Some(0.01),
            THRESHOLD,
        ));
    }

    #[test]
    fn threshold_boundary_equal_speaks() {
        // `< threshold` suppresses, so `== threshold` speaks.
        assert!(!suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            Some(0.80),
            THRESHOLD,
        ));
    }

    #[test]
    fn threshold_boundary_just_below_suppresses() {
        assert!(suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            Some(0.79),
            THRESHOLD,
        ));
    }

    #[test]
    fn non_default_threshold_suppresses_normally_confident_wake() {
        // Spec scenario "Threshold is env-tunable": a 0.95 threshold suppresses
        // a 0.90 wake that would have spoken under the 0.80 default.
        assert!(suppress_wakeword_no_toolcall_error(
            "wakeword",
            &no_toolcall_failure(),
            Some(0.90),
            0.95,
        ));
    }

    #[test]
    fn non_no_route_failure_never_suppressed() {
        // Real errors (no "did not pick any tool" marker) always speak, even on
        // a low-confidence wakeword turn.
        assert!(!suppress_wakeword_no_toolcall_error(
            "wakeword",
            &other_failure(),
            Some(0.10),
            THRESHOLD,
        ));
    }
}

#[cfg(test)]
mod follow_up_signal_tests {
    //! Group 2.3 seam: the `Ok(outcome)` branch attaches the satellite
    //! re-arm signal to the result envelope when (and only when) a skill
    //! returned `follow_up: Some(..)`. The full skill→router→open-window
    //! integration is exercised by the BBC consumer (Group 6.3) and the
    //! routing/state matrix (Group 9, on the Group 8 seam); this locks the
    //! pure response-shaping seam.
    use super::*;

    #[test]
    fn signal_flattens_into_an_object_result() {
        let mut result = json!({ "played": "radio4" });
        attach_follow_up_signal(&mut result, 10_000);
        assert_eq!(
            result["played"],
            json!("radio4"),
            "existing fields preserved"
        );
        assert_eq!(result["expecting_followup"], json!(true));
        assert_eq!(result["followup_window_ms"], json!(10_000));
    }

    #[test]
    fn signal_wraps_a_non_object_result() {
        let mut result = json!("a bare string");
        attach_follow_up_signal(&mut result, 8_000);
        assert_eq!(result["value"], json!("a bare string"));
        assert_eq!(result["expecting_followup"], json!(true));
        assert_eq!(result["followup_window_ms"], json!(8_000));
    }

    #[test]
    fn signal_coexists_with_a_tts_diagnostic_on_a_wrapped_result() {
        // Combined shape: a non-object skill result, then a TTS diagnostic
        // attach (which wraps under `value` + adds `tts`), then the follow-up
        // signal. All four keys must coexist — no collision.
        use crate::tts::TtsDiagnostic;
        let mut result = json!("bare");
        attach_tts_diagnostic(&mut result, Some(TtsDiagnostic::skipped_superseded()));
        attach_follow_up_signal(&mut result, 5_000);
        assert_eq!(result["value"], json!("bare"));
        assert!(result.get("tts").is_some(), "tts diagnostic preserved");
        assert_eq!(result["expecting_followup"], json!(true));
        assert_eq!(result["followup_window_ms"], json!(5_000));
    }
}
