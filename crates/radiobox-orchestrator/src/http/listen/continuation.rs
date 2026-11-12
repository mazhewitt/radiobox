//! Continuation window wiring for `/listen`
//! (`.scratch/satellite-post-wake-endpointing/02`, option C). The decisions
//! are pure in `crate::continuation`; this is the executor.
//!
//! - Open: a transcript ending in whisper's truncation marker that no
//!   deterministic pre-claim takes is NOT routed. The orchestrator holds the
//!   prefix as a `Continuation` pending and keeps the listen window (and
//!   duck) open with `expecting_followup` and NO `tts` — the satellite cues
//!   a tts-less follow-up arm with its listening boop
//!   (`turn_policy.plan_follow_up_cue`).
//! - Join: the next `source=follow_up` capture is joined to the prefix and
//!   routed through the FULL router (pre-claims first), never the follow-up
//!   decider (`follow_up::resolve_continuation`). Stop / dismissal /
//!   courtesy drop the prefix instead.
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::response::{IntoResponse, Response};
use radiobox_common::span::SpanGuard;
use serde_json::json;
use uuid::Uuid;

use crate::continuation::{
    continuation_clarification, continuation_needed, CONTINUATION_SKILL, CONTINUATION_WINDOW_MS,
};
use crate::server::ServerState;
use crate::skills::{OrchestratorContext, RouteResult};

use super::super::{attach_follow_up_signal, ok};
use super::activation::record_listen_activation;
use super::endings::end_listen;
use super::turn_decision::{turn_ending, TurnEndingKind};

/// What `/listen` does with a routed-or-held transcript.
pub(super) enum ContinuationRoute {
    /// An ordinary turn: fall through to the shared Ok/Err handling.
    Routed(RouteResult, SpanGuard),
    /// A truncated command held for its continuation (or dropped because a
    /// newer wake superseded it): finish with [`HeldTurn::finish`].
    Held(HeldTurn),
}

/// A truncated command the router never saw. Its listen-window bookkeeping
/// and activation record are enacted by [`HeldTurn::finish`].
pub(super) struct HeldTurn {
    opened: bool,
    turn_epoch: u64,
    listen_token: Option<u64>,
    recv_span: SpanGuard,
}

/// Route `utterance` as a normal turn — unless it is a truncated command no
/// pre-claim takes, in which case hold it for a continuation window. A
/// transcript without the marker takes the unchanged `route` path.
pub(super) async fn route_or_open_continuation(
    state: &Arc<ServerState>,
    ctx: &OrchestratorContext,
    utterance: radiobox_voice::Utterance,
    turn_epoch: u64,
    listen_token: Option<u64>,
    recv_span: SpanGuard,
) -> ContinuationRoute {
    let Some(prefix) = continuation_needed(&utterance.text, false) else {
        return ContinuationRoute::Routed(
            state.skill_router.route(ctx, utterance).await,
            recv_span,
        );
    };
    // Pre-claims first: "stop..." / "pause..." still route as today.
    if let Some(claimed) = state.skill_router.route_claimed(ctx, &utterance).await {
        return ContinuationRoute::Routed(claimed, recv_span);
    }
    let deadline = Instant::now() + Duration::from_millis(CONTINUATION_WINDOW_MS);
    // Epoch-gated: a newer wake while resolving supersedes this turn and
    // the prefix is dropped.
    let opened = state
        .conversation
        .open_follow_up(continuation_clarification(&prefix), deadline, turn_epoch)
        .await;
    if opened {
        tracing::info!(
            prefix_len = prefix.chars().count(),
            "continuation_opened: truncated transcript — awaiting the rest"
        );
    }
    ContinuationRoute::Held(HeldTurn {
        opened,
        turn_epoch,
        listen_token,
        recv_span,
    })
}

impl HeldTurn {
    /// Enact the held turn's ending: listen-window bookkeeping, the
    /// activation record (the truncated capture's WAV + transcript, so the
    /// turn audit sees it), and the response — `expecting_followup` with no
    /// `tts` when the window opened.
    pub(super) async fn finish(
        mut self,
        state: &Arc<ServerState>,
        turn_id: Uuid,
        wav: Option<Vec<u8>>,
        asr: Option<crate::activations::AsrInfo>,
        started_at: Instant,
        wake_confidence: Option<f32>,
    ) -> Response {
        let ending = turn_ending(TurnEndingKind::ContinuationHeld {
            opened: self.opened,
        });
        if let (Some(mark), true) = (ending.mark, self.turn_epoch > 0) {
            state
                .conversation
                .mark_turn_outcome(self.turn_epoch, mark)
                .await;
        }
        // The window and duck stay held when the continuation opened: the
        // follow-up capture's own `complete`, a barge-in, or the watchdog
        // ends them. Superseded: end the window now.
        end_listen(state, ending.end_listen, self.listen_token).await;
        let label = if self.opened { "opened" } else { "superseded" };
        self.recv_span.set_attr("continuation", label.to_string());
        self.recv_span.end(true);
        record_listen_activation(
            state,
            turn_id,
            wav,
            asr,
            Some(CONTINUATION_SKILL),
            crate::activations::IntentVia::None,
            Some(format!("continuation_{label}")),
            None,
            ending.activation,
            started_at,
            None,
            crate::skills::RoutePath::AggregatorFallthrough,
            None,
            false,
            None,
            wake_confidence,
        )
        .await;
        let mut value = json!({ "continuation": label });
        if self.opened {
            attach_follow_up_signal(&mut value, CONTINUATION_WINDOW_MS);
        }
        ok(None, value).into_response()
    }
}
