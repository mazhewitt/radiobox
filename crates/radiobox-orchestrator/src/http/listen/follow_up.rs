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
use crate::conversation::{Clarification, ClarificationKind};
use crate::server::ServerState;

use super::super::{attach_follow_up_signal, ok};
use super::turn_decision::{
    decide_follow_up_close, decide_keep_listening, decider_label, follow_up_action_label,
    KeepListening,
};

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
        /// The joined command a continuation reply routed
        /// (`.scratch/satellite-post-wake-endpointing/02`): the turn's
        /// activation records it as the transcript, not the bare reply.
        joined: Option<String>,
    },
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
    let remaining_ms = match decide_keep_listening(deadline, Instant::now()) {
        KeepListening::Remaining(ms) => ms,
        KeepListening::Expired => {
            // Window expired while we were resolving — close + restore, no re-arm.
            state.conversation.close_follow_up().await;
            state.conversation.complete(state, listen_token).await;
            recv_span.set_attr("follow_up", "expired".to_string());
            recv_span.end(true);
            return ok(None, json!({"follow_up": "expired"})).into_response();
        }
    };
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
    if pending.kind == ClarificationKind::Continuation {
        return resolve_continuation(
            state,
            ctx,
            utterance_text,
            &pending,
            listen_token,
            turn_epoch,
            recv_span,
        )
        .await;
    }
    if pending.kind == ClarificationKind::ShoppingItem {
        return resolve_shopping_item_reply(
            state,
            ctx,
            utterance_text,
            &pending,
            deadline,
            listen_token,
            turn_epoch,
            recv_span,
        )
        .await;
    }
    let pre = crate::follow_up::precheck_in_window(&pending, utterance_text);
    let decider = crate::follow_up::GemmaDecider {
        voice_config: (*state.voice_config).clone(),
    };
    let decision =
        crate::follow_up::resolve_decision(&decider, &pending, utterance_text, pre).await;
    let decider_label = decider_label(pre, &decision);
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
        // Stop / dismissal / courtesy: close the window without a turn
        // (`complete` restores the ducked playback, except after a stop).
        crate::follow_up::FollowUpAction::Stop
        | crate::follow_up::FollowUpAction::Dismiss
        | crate::follow_up::FollowUpAction::Courtesy => {
            close_window(state, &action, listen_token, recv_span).await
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
                    joined: None,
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
            // (no aggregator net). Picker-confident-or-discard, plus the
            // open-prompt answer (rule 1) and fail-aloud (rule 2) arms.
            let routed = state
                .skill_router
                .route_picker_only(&ctx_fu, radiobox_voice::Utterance::text(cmd.clone()))
                .await;
            let arm = crate::follow_up::decide_command_arm(
                &pending,
                &cmd,
                routed.as_ref().map(|rr| {
                    (
                        rr.skill_id,
                        crate::follow_up::RoutedDispatch::of(&rr.result),
                    )
                }),
            );
            let route = match arm {
                crate::follow_up::CommandArmAction::Discard => {
                    // Could not place it — keep listening, silently
                    // (window stays open, round NOT consumed).
                    return FollowUpFlow::Respond(
                        follow_up_keep_listening(state, deadline, listen_token, recv_span).await,
                    );
                }
                crate::follow_up::CommandArmAction::AnswerOpenPrompt { request } => {
                    // Rule 1: the reply is the open question's answer —
                    // re-enter the asking skill with it as its request.
                    recv_span.set_attr("follow_up_action", "run_answer".to_string());
                    state
                        .skill_router
                        .dispatch_to_skill(
                            &ctx_fu,
                            &pending.skill,
                            radiobox_voice::Utterance::text(request),
                        )
                        .await
                        .or(routed)
                        .expect("AnswerOpenPrompt ⇒ the picker routed to a registered skill")
                }
                crate::follow_up::CommandArmAction::Run
                | crate::follow_up::CommandArmAction::FailAloud => {
                    routed.expect("Run/FailAloud ⇒ routed is Some")
                }
            };
            let new_epoch = state.conversation.begin_follow_up_turn().await;
            crate::conversation::set_turn_epoch(new_epoch);
            *turn_epoch = new_epoch;
            // Same session, advanced epoch: re-stamp the span's
            // epoch; `session_id` stays the conversation anchor.
            recv_span.set_attr("epoch", new_epoch as i64);
            state.conversation.begin_resolving(&cmd, new_epoch).await;
            FollowUpFlow::Run {
                route: voice_acted_on_failure(state, route).await,
                recv_span,
                joined: None,
            }
        }
    }
}

/// Stop / dismissal / courtesy: close the window without a turn (`complete`
/// restores the ducked playback, except after a stop).
async fn close_window(
    state: &Arc<ServerState>,
    action: &crate::follow_up::FollowUpAction,
    listen_token: Option<u64>,
    mut recv_span: SpanGuard,
) -> FollowUpFlow {
    let close =
        decide_follow_up_close(action).expect("stop/dismiss/courtesy always close the window");
    if close.note_user_stopped {
        state.conversation.note_user_stopped().await;
    }
    if let Some(ack) = close.ack {
        dispatch_confirmation(state, ack).await;
    }
    state.conversation.close_follow_up().await;
    state.conversation.complete(state, listen_token).await;
    if let Some(outcome) = close.outcome_attr {
        recv_span.set_attr("outcome", outcome);
    }
    recv_span.end(true);
    FollowUpFlow::Respond(ok(None, json!({"follow_up": close.body_label})).into_response())
}

/// A capture spoken into a continuation window
/// (`.scratch/satellite-post-wake-endpointing/02`): stop / dismissal /
/// courtesy drop the held prefix; anything else is JOINED to it and routed
/// through the FULL router as a new same-session turn — never the
/// follow-up decider (joined text is a command, not an answer).
async fn resolve_continuation(
    state: &Arc<ServerState>,
    ctx: &crate::skills::OrchestratorContext,
    utterance_text: &str,
    pending: &Clarification,
    listen_token: Option<u64>,
    turn_epoch: &mut u64,
    mut recv_span: SpanGuard,
) -> FollowUpFlow {
    recv_span.set_attr("source", "follow_up".to_string());
    recv_span.set_attr("pending_kind", pending.kind.as_str());
    let joined = match crate::continuation::resolve_continuation_reply(
        &pending.original_query,
        utterance_text,
    ) {
        crate::continuation::ContinuationReply::Close(action) => {
            recv_span.set_attr(
                "follow_up_action",
                follow_up_action_label(&action).to_string(),
            );
            return close_window(state, &action, listen_token, recv_span).await;
        }
        crate::continuation::ContinuationReply::Join(joined) => joined,
    };
    tracing::info!(
        joined_len = joined.chars().count(),
        "continuation_joined: routing the joined command"
    );
    recv_span.set_attr("continuation", "joined".to_string());
    let new_epoch = state.conversation.begin_follow_up_turn().await;
    crate::conversation::set_turn_epoch(new_epoch);
    *turn_epoch = new_epoch;
    recv_span.set_attr("epoch", new_epoch as i64);
    state.conversation.begin_resolving(&joined, new_epoch).await;
    // One hop: the joined turn may not open a further window.
    let mut ctx_fu = ctx.clone();
    ctx_fu.is_follow_up = true;
    let route = state
        .skill_router
        .route(&ctx_fu, radiobox_voice::Utterance::text(joined.clone()))
        .await;
    FollowUpFlow::Run {
        route,
        recv_span,
        joined: Some(joined),
    }
}

/// A reply to the shopping item check's "I heard '<item>'. What should I
/// add?" (openspec change `shopping-item-check-ask-again`). It never reaches
/// the follow-up decider, the picker or any LLM. The mic is open without a
/// wake word, so the reply is read in a fixed order:
///
/// 1. stop / dismissal close the window and drop the held item; a courtesy
///    phrase closes it but is no answer (the held item stays for the
///    no-answer send);
/// 2. no word in it, or only hesitations / bare non-answer words ("um...",
///    "you.", "okay"): no answer, the window keeps listening;
/// 3. already a shopping add (the shopping regex): the item, second attempt;
/// 4. another skill's claim takes it AND is resolved without a model
///    (`Claim::resolved_without_model`): a command, run as a new turn; the
///    held item stays for the no-answer send. A keyword-only claim is not;
/// 5. more than six words: not an answer, the window keeps listening;
/// 6. otherwise "add <reply> to the shopping list" (leading hesitations
///    dropped): the item, second attempt.
#[allow(clippy::too_many_arguments)]
async fn resolve_shopping_item_reply(
    state: &Arc<ServerState>,
    ctx: &crate::skills::OrchestratorContext,
    utterance_text: &str,
    pending: &Clarification,
    deadline: Instant,
    listen_token: Option<u64>,
    turn_epoch: &mut u64,
    mut recv_span: SpanGuard,
) -> FollowUpFlow {
    use crate::follow_up::{FollowUpAction, PreCheck};
    use crate::skills::shopping_list::{item_reply_as_add, item_reply_framed};
    recv_span.set_attr("source", "follow_up".to_string());
    recv_span.set_attr("pending_kind", pending.kind.as_str());
    let close = match crate::follow_up::precheck(utterance_text) {
        PreCheck::Stop => Some(FollowUpAction::Stop),
        PreCheck::Dismissal => Some(FollowUpAction::Dismiss),
        PreCheck::Courtesy => Some(FollowUpAction::Courtesy),
        _ => None,
    };
    if let Some(action) = close {
        if action != FollowUpAction::Courtesy {
            state.shopping_item_gate.take_held();
        }
        recv_span.set_attr(
            "follow_up_action",
            follow_up_action_label(&action).to_string(),
        );
        return close_window(state, &action, listen_token, recv_span).await;
    }
    let utt = radiobox_voice::Utterance::text(utterance_text);
    let mut ctx_fu = ctx.clone();
    ctx_fu.is_follow_up = true;
    let item = match item_reply_as_add(utterance_text) {
        Some(resolved) => Some(resolved),
        None if !utterance_text.chars().any(char::is_alphanumeric) => None,
        None if crate::skills::shopping_item_check::is_non_answer(utterance_text) => None,
        // Only a claim fully resolved without a model is a command here: a
        // bare keyword claim ("... on BBC iPlayer") would hand open-mic
        // speech to a model, so it falls through to the word cap.
        None => match state.skill_router.claim_only(&ctx_fu, &utt).await {
            Some((skill, claim)) if claim.resolved_without_model() => {
                recv_span.set_attr("follow_up_action", "run_command".to_string());
                begin_reply_turn(state, utterance_text, turn_epoch, &mut recv_span).await;
                let route = state
                    .skill_router
                    .dispatch_claimed(&ctx_fu, skill, utt, claim)
                    .await
                    .expect("a skill that claimed is registered");
                return FollowUpFlow::Run {
                    route,
                    recv_span,
                    joined: None,
                };
            }
            _ => item_reply_framed(utterance_text),
        },
    };
    let Some(resolved) = item else {
        return FollowUpFlow::Respond(
            follow_up_keep_listening(state, deadline, listen_token, recv_span).await,
        );
    };
    // The answer is taken: the pending no-answer send must not also fire.
    state.shopping_item_gate.take_held();
    recv_span.set_attr("follow_up_action", "run_answer".to_string());
    begin_reply_turn(state, &resolved.heard_text, turn_epoch, &mut recv_span).await;
    ctx_fu.shopping_item_reply = true;
    let result = crate::skills::shopping_list::dispatch_shopping_list(
        &ctx_fu,
        &resolved,
        radiobox_voice::IntentVia::Regex,
    )
    .await;
    FollowUpFlow::Run {
        route: crate::skills::RouteResult {
            skill_id: "shopping-list",
            result,
            route_path: crate::skills::RoutePath::Claimed,
            picker_pick: None,
            picker_invalid_response: false,
            picker_kind: None,
        },
        recv_span,
        joined: None,
    }
}

/// A resolved reply runs as a new same-session turn: close the window, bump
/// the epoch (written back to `turn_epoch` and the span), echo `resolving`.
async fn begin_reply_turn(
    state: &Arc<ServerState>,
    utterance: &str,
    turn_epoch: &mut u64,
    recv_span: &mut SpanGuard,
) {
    let new_epoch = state.conversation.begin_follow_up_turn().await;
    crate::conversation::set_turn_epoch(new_epoch);
    *turn_epoch = new_epoch;
    recv_span.set_attr("epoch", new_epoch as i64);
    state.conversation.begin_resolving(utterance, new_epoch).await;
}

/// Rule 2 (`.scratch/bbc-resume-after-pause/03`): a follow-up reply the box
/// ACTED ON never fails silently. If the dispatch failed and no lower layer
/// already voiced it, speak "Sorry, I couldn't find that." now and hand the
/// diagnostic to the shared Err path as already-spoken (so it neither stays
/// silent nor double-speaks). A success, or a failure the skill voiced
/// itself, passes through unchanged.
async fn voice_acted_on_failure(
    state: &Arc<ServerState>,
    mut route: crate::skills::RouteResult,
) -> crate::skills::RouteResult {
    if let Err(failure) = route.result.as_mut() {
        if failure.existing_error_tts.is_none() {
            let diag = crate::confirmation::speak_error(state, ACTED_ON_FAILURE_SPEECH).await;
            failure.existing_error_tts = diag.and_then(|d| serde_json::to_value(d).ok());
        }
        failure.speak_error_on_failure = false;
    }
    route
}

/// What a failed, acted-on follow-up says (rule 2).
const ACTED_ON_FAILURE_SPEECH: &str = "Sorry, I couldn't find that.";
