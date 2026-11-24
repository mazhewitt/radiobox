//! Enactors for `/listen` turn endings: the listen-window bookkeeping a
//! [`turn_ending`] prescribes, and the pre-router validation-failure ending.
use std::sync::Arc;
use std::time::Instant;

use axum::response::Response;
use radiobox_common::span::SpanGuard;
use uuid::Uuid;

use crate::server::ServerState;

use super::super::errors::AppError;
use super::super::listening::finalize_listen_error;
use super::activation::record_listen_activation;
use super::turn_decision::{turn_ending, EndListen, TurnEndingKind};

/// Enact a [`turn_ending`]'s `end_listen`: `WithToken` `complete`s the
/// conversation here, under the turn's own token; `ByErrorFinalizer` (the
/// finalizer completes) and `Deferred` do nothing.
pub(super) async fn end_listen(
    state: &Arc<ServerState>,
    end: EndListen,
    listen_token: Option<crate::conversation::ListenToken>,
) {
    match end {
        EndListen::WithToken => state.conversation.complete(state, listen_token).await,
        EndListen::ByErrorFinalizer | EndListen::Deferred => {}
    }
}

/// Render a pre-router validation failure (bad multipart, missing WAV):
/// end the span, return the spoken validation error, and record an
/// `Error` activation.
pub(super) async fn validation_failure(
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
    // The multipart never parsed, so the turn's token is unknown: `None`
    // ends whichever window is current.
    let error = AppError::validation(None, err_msg.clone());
    let response = finalize_listen_error(state, error, None, None, true, None).await;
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
