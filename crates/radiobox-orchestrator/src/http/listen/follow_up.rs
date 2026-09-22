//! No-wake follow-up resolution for `/listen` (Group 3 executor): classify a
//! `source=follow_up` capture against the live clarification and either
//! respond terminally or hand a resolved `RouteResult` back to the shared
//! Ok/Err handling in `post_listen`.
use std::sync::Arc;
use std::time::Instant;

use axum::response::{IntoResponse, Response};
use radiobox_common::span::SpanGuard;
use serde_json::json;

use crate::confirmation::dispatch_confirmation;
use crate::conversation::Clarification;
use crate::server::ServerState;

use super::super::{attach_follow_up_signal, ok};

/// Outcome of resolving a follow-up capture.
pub(super) enum FollowUpFlow {
    /// Terminal — the receive span has ended; respond with this.
    Respond(Response),
    /// A resolved RUN turn (class 2/3): fall through to the shared Ok/Err
    /// handling with this already-dispatched `RouteResult`. Hands the
    /// receive span back to the caller.
    Run {
        route: crate::skills::RouteResult,
        recv_span: SpanGuard,
    },
}

/// Short diagnostic label for a resolved [`crate::follow_up::FollowUpAction`].
fn follow_up_action_label(action: &crate::follow_up::FollowUpAction) -> &'static str {
    use crate::follow_up::FollowUpAction::*;
    match action {
        Stop => "stop",
        Dismiss => "dismiss",
        Courtesy => "courtesy",
        RunAnswer { .. } => "run_answer",
        RunCommand { .. } => "run_command",
        Discard => "discard",
    }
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
    attach_follow_up_signal(&mut value, remaining_ms);
    recv_span.set_attr("follow_up", "kept_listening".to_string());
    recv_span.end(true);
    ok(None, value).into_response()
}

/// Resolve a `source=follow_up` capture against the live `pending`
/// clarification by the layered order in `crate::follow_up`, rather than
/// the normal claim/picker/aggregator route.
///
/// On a RUN action (class 2/3) this bumps the conversation epoch via
/// `begin_follow_up_turn` and writes the NEW epoch back through
/// `turn_epoch`, so the shared Ok/Err block in `post_listen` marks the
/// outcome (and records the activation) on the RIGHT (new) epoch.
#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve_follow_up(
    state: &Arc<ServerState>,
    ctx: &crate::skills::OrchestratorContext,
    utterance_text: &str,
    pending: Clarification,
    deadline: Instant,
    listen_token: Option<u64>,
    turn_epoch: &mut u64,
    mut recv_span: SpanGuard,
) -> FollowUpFlow {
    let pre = crate::follow_up::precheck_in_window(&pending, utterance_text);
    let decider = crate::follow_up::GemmaDecider {
        voice_config: (*state.voice_config).clone(),
    };
    let decision =
        crate::follow_up::resolve_decision(&decider, &pending, utterance_text, pre).await;
    // The decider's raw verdict, recorded BEFORE `classify` folds it into an
    // action. `unrelated` and `command` both resolve to the class-2 command
    // arm now (`.scratch/archive/follow-up-window-real-command-discarded/01`), so
    // without this the false-wake/cross-talk analytics could not tell a
    // mislabelled real command from one the decider recognised. Only
    // meaningful when the decider actually ran (a pre-check short-circuit
    // makes `resolve_decision` return a placeholder).
    let decider_label = if pre == crate::follow_up::PreCheck::Continue {
        Some(match &decision {
            Ok(crate::follow_up::FollowUpDecision::Answer { .. }) => "answer",
            Ok(crate::follow_up::FollowUpDecision::Command) => "command",
            Ok(crate::follow_up::FollowUpDecision::Unrelated) => "unrelated",
            Err(_) => "error",
        })
    } else {
        None
    };
    let action = crate::follow_up::classify(&pending, utterance_text, pre, decision);
    recv_span.set_attr("source", "follow_up".to_string());
    if let Some(label) = decider_label {
        recv_span.set_attr("follow_up_decider", label.to_string());
    }
    recv_span.set_attr(
        "follow_up_action",
        follow_up_action_label(&action).to_string(),
    );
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
            state.conversation.complete(state, listen_token).await;
            recv_span.end(true);
            FollowUpFlow::Respond(ok(None, json!({"follow_up": "stopped"})).into_response())
        }
        crate::follow_up::FollowUpAction::Dismiss => {
            // Brief ack so the user knows they were heard (distinct
            // from a silent timeout), close the window, and restore
            // the ducked playback (`complete` resumes on ListenDucked).
            dispatch_confirmation(state, "Okay.").await;
            state.conversation.close_follow_up().await;
            state.conversation.complete(state, listen_token).await;
            recv_span.end(true);
            FollowUpFlow::Respond(ok(None, json!({"follow_up": "dismissed"})).into_response())
        }
        crate::follow_up::FollowUpAction::Courtesy => {
            // A courtesy sign-off ("thank you") ends the exchange: close
            // the window and restore the ducked playback, but say NOTHING
            // — the dismissal's "Okay." would talk over the sign-off, and
            // an unclaimed courtesy turn used to end on a spoken error
            // (`.scratch/archive/courtesy-phrase-turns/01`).
            state.conversation.close_follow_up().await;
            state.conversation.complete(state, listen_token).await;
            recv_span.set_attr("outcome", "courtesy");
            recv_span.end(true);
            FollowUpFlow::Respond(ok(None, json!({"follow_up": "courtesy"})).into_response())
        }
        crate::follow_up::FollowUpAction::Discard => {
            // Cross-talk / unparseable / unrelated: keep the window
            // open until its deadline (do NOT close, do NOT consume
            // the round, hold the duck). Tell the satellite to keep
            // listening for the REMAINING window.
            FollowUpFlow::Respond(
                follow_up_keep_listening(state, deadline, listen_token, recv_span).await,
            )
        }
        crate::follow_up::FollowUpAction::RunAnswer { skill, candidate } => {
            // The chosen candidate's id, for a skill whose candidates carry a
            // machine handle the spoken label cannot reconstruct (BBC's
            // `episode-<programme_id>-<episode_pid>`). Skills that mint
            // title-shaped ids ignore it and keep resolving the label.
            ctx_fu.follow_up_candidate_id = Some(candidate.id.clone());
            // Class 3: re-enter the originating skill with the chosen
            // candidate as a new SAME-session turn (epoch++). Reassign
            // `turn_epoch` and record a `Resolving` echo so the shared
            // Ok/Err block marks the outcome on the RIGHT (new) epoch.
            let new_epoch = state.conversation.begin_follow_up_turn().await;
            crate::conversation::set_turn_epoch(new_epoch);
            *turn_epoch = new_epoch;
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
                Some(rr) => FollowUpFlow::Run {
                    route: rr,
                    recv_span,
                },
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
                        .mark_turn_outcome(new_epoch, crate::conversation::TurnOutcome::Failed)
                        .await;
                    state.conversation.complete(state, listen_token).await;
                    recv_span.end(true);
                    FollowUpFlow::Respond(
                        ok(None, json!({"follow_up": "discarded"})).into_response(),
                    )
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
                    *turn_epoch = new_epoch;
                    // Same session, advanced epoch: re-stamp the span's
                    // epoch; `session_id` stays the conversation anchor.
                    recv_span.set_attr("epoch", new_epoch as i64);
                    state.conversation.begin_resolving(&cmd, new_epoch).await;
                    FollowUpFlow::Run {
                        route: routed.expect("Run ⇒ routed is Some"),
                        recv_span,
                    }
                }
                crate::follow_up::CommandArmAction::Discard => {
                    // Could not confidently route — keep listening
                    // (window stays open, round NOT consumed).
                    FollowUpFlow::Respond(
                        follow_up_keep_listening(state, deadline, listen_token, recv_span).await,
                    )
                }
            }
        }
    }
}
