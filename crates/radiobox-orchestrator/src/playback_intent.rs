//! Orchestrator-side playback intent state machine.
//!
//! Replaces the scattered per-skill `should_unpause_after` policy with a
//! single in-memory view of "what should we do at end-of-listen?". See
//! `openspec/changes/playback-intent-state-machine/design.md` for the
//! decision record.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::Provider;

#[derive(Debug, Clone, Copy)]
pub enum PlaybackIntent {
    /// Boot state — no provider has played in this session.
    Idle,
    /// A provider is actively playing.
    Playing,
    /// `/listening/start` paused a previously-playing provider; a resume
    /// is owed at end-of-listen. `prior` is informational (used for
    /// logging only — `end_listen` reads the current provider at resume
    /// time per design D5). `token` is the listen window this duck
    /// belongs to; `end_listen` compare-and-swaps on it to avoid
    /// stomping on a back-to-back fresh duck.
    ListenDucked {
        prior: PriorState,
        token: u64,
    },
    /// The user explicitly stopped or paused playback. No automatic
    /// resume permitted until the user issues a new play/resume.
    UserStopped,
}

#[derive(Debug, Clone, Copy)]
pub struct PriorState {
    pub provider: Provider,
}

/// A successful play/resume dispatch transitions intent to `Playing`.
/// Clears `UserStopped` if set.
pub async fn enter_playing(state: &Arc<ServerState>, _provider: Provider) {
    let mut intent = state.playback_intent.write().await;
    *intent = PlaybackIntent::Playing;
}

/// A successful stop/pause dispatch transitions intent to `UserStopped`.
pub async fn enter_user_stopped(state: &Arc<ServerState>) {
    let mut intent = state.playback_intent.write().await;
    *intent = PlaybackIntent::UserStopped;
}

/// `/listening/start` ducked playback. Only transition when prior was
/// `Playing`; leave `Idle` / `UserStopped` / already-`ListenDucked`
/// unchanged. The `token` is captured into `ListenDucked` so
/// `end_listen` can compare-and-swap and avoid clobbering a fresh duck
/// that raced in.
///
/// Returns `true` when the transition happened so callers can log "we
/// owe a resume".
pub async fn enter_listen_ducked(state: &Arc<ServerState>, token: u64) -> bool {
    let mut intent = state.playback_intent.write().await;
    if let PlaybackIntent::Playing = *intent {
        let provider = *state.current_provider.read().await;
        *intent = PlaybackIntent::ListenDucked {
            prior: PriorState { provider },
            token,
        };
        true
    } else {
        false
    }
}

/// End-of-listen central path. Idempotent — guarded by
/// `state.current_listen_token` so cancel + watchdog (or cancel + listen,
/// or duplicate cancels) collapse to a single resume.
///
/// `token` is the window the caller is ending. When `Some`, must match
/// the active window or this call is a no-op (stale). When `None`
/// (legacy callers without a captured token), matches whatever window is
/// currently active.
///
/// On `ListenDucked { token: t }`, calls `attempt_implicit_unpause`
/// (which routes to the provider-appropriate resume) and transitions to
/// `Playing` — but only if the intent at the end-of-resume is still
/// `ListenDucked { token: t }`. If a fresh `/listening/start` raced in
/// and re-ducked the playback with a new token, the new `ListenDucked`
/// is preserved and the new window's end path will run its own resume.
/// Other states (`UserStopped`, `Idle`, `Playing`) are no-ops.
pub async fn end_listen(state: &Arc<ServerState>, token: Option<u64>) {
    // Atomic claim-and-clear of the active-window token. Only one end
    // path per listen window wins this check; subsequent calls see
    // `current=None` and bail.
    let claimed_token = {
        let mut current = state.current_listen_token.write().await;
        let active = match (*current, token) {
            (Some(c), Some(t)) => c == t,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !active {
            return;
        }
        let claimed = *current;
        *current = None;
        claimed
    };

    // Snapshot the intent under a read lock to decide whether a resume
    // is owed. Drop the read lock before calling the resume HTTP path
    // (which acquires `current_provider`).
    let owes_resume = {
        let intent = state.playback_intent.read().await;
        matches!(*intent, PlaybackIntent::ListenDucked { .. })
    };
    if !owes_resume {
        return;
    }

    crate::http::attempt_implicit_unpause(state).await;

    // Compare-and-swap: only transition to Playing if the state is
    // still our `ListenDucked { token: <claimed> }`. If a fresh
    // `/listening/start` re-ducked during the resume HTTP call, the
    // new ListenDucked carries a different token — leave it alone so
    // the new window's end path handles its own resume.
    let mut intent = state.playback_intent.write().await;
    if let PlaybackIntent::ListenDucked { token: t, .. } = *intent {
        if Some(t) == claimed_token {
            *intent = PlaybackIntent::Playing;
        }
    }
}

// Tests for this module live in `tests/playback_intent.rs` — they build a
// real `ServerState` via the existing `http_common::test_config()` harness
// instead of duplicating the config literal here.
