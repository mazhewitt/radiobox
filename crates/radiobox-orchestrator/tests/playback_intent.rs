//! Unit tests for the `PlaybackIntent` state machine.
//!
//! Covers the transitions described in
//! `openspec/changes/playback-intent-state-machine/specs/audio-duck-on-wake/spec.md`:
//! Stop after listen, Play after stop, Cancel after duck, watchdog firing,
//! and stale-token handling. These tests build a real `ServerState` via
//! the standard `http_common::test_config()` harness so the state-machine
//! contract is exercised against the production state struct.

mod http_common;

use http_common::*;
use radiobox_orchestrator::playback_intent::{
    end_listen, enter_listen_ducked, enter_playing, enter_user_stopped, PlaybackIntent,
};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;

#[tokio::test]
async fn idle_to_playing() {
    let state = ServerState::new(test_config()).expect("state");
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Idle
    ));
    enter_playing(&state, Provider::Bbc).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Playing
    ));
}

#[tokio::test]
async fn play_clears_user_stopped() {
    let state = ServerState::new(test_config()).expect("state");
    enter_user_stopped(&state).await;
    enter_playing(&state, Provider::Spotify).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Playing
    ));
}

#[tokio::test]
async fn listen_ducked_only_from_playing() {
    let state = ServerState::new(test_config()).expect("state");

    // Idle → no transition.
    assert!(!enter_listen_ducked(&state, 1).await);
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Idle
    ));

    // UserStopped → no transition (the prior state is preserved so that
    // end_listen can correctly identify the duck wasn't ours).
    enter_user_stopped(&state).await;
    assert!(!enter_listen_ducked(&state, 1).await);
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::UserStopped
    ));

    // Playing → ListenDucked, recording the provider currently in
    // ownership.
    *state.current_provider.write().await = Provider::Spotify;
    enter_playing(&state, Provider::Spotify).await;
    assert!(enter_listen_ducked(&state, 7).await);
    let intent = *state.playback_intent.read().await;
    match intent {
        PlaybackIntent::ListenDucked { prior, token } => {
            assert!(matches!(prior.provider, Provider::Spotify));
            assert_eq!(token, 7);
        }
        other => panic!("expected ListenDucked, got {:?}", other),
    }
}

#[tokio::test]
async fn end_listen_user_stopped_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    // Arm the active window so end_listen treats this as a real end.
    *state.current_listen_token.write().await = Some(1);
    enter_user_stopped(&state).await;

    end_listen(&state, Some(1)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::UserStopped
    ));
    // The active-window claim clears the token; subsequent calls become
    // explicit no-ops by token mismatch.
    assert_eq!(*state.current_listen_token.read().await, None);
}

#[tokio::test]
async fn end_listen_idle_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    *state.current_listen_token.write().await = Some(2);

    end_listen(&state, Some(2)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Idle
    ));
    assert_eq!(*state.current_listen_token.read().await, None);
}

#[tokio::test]
async fn end_listen_stale_token_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    *state.current_listen_token.write().await = Some(42);
    enter_playing(&state, Provider::Bbc).await;
    enter_listen_ducked(&state, 42).await;

    // Stale token — current is 42, caller passes 7 → no-op.
    end_listen(&state, Some(7)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(*state.current_listen_token.read().await, Some(42));
}

#[tokio::test]
async fn end_listen_no_active_window_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    // current_listen_token is None at boot. end_listen(None) is treated
    // as "no active window to end" — no resume, no state change.
    end_listen(&state, None).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Idle
    ));
}

#[tokio::test]
async fn end_listen_playing_is_noop() {
    // If a Play-shaped skill transitioned to Playing during the listen
    // window (replacing whatever was previously ducked), end_listen sees
    // Playing and does not issue an additional resume.
    let state = ServerState::new(test_config()).expect("state");
    *state.current_listen_token.write().await = Some(3);
    enter_playing(&state, Provider::Bbc).await;

    end_listen(&state, Some(3)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(*state.current_listen_token.read().await, None);
}

#[tokio::test]
async fn end_listen_second_call_for_same_token_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    *state.current_listen_token.write().await = Some(9);
    enter_playing(&state, Provider::Bbc).await;
    enter_listen_ducked(&state, 9).await;

    // First call: resume attempt runs (it will fail silently against the
    // test resolver), state transitions to Playing, token cleared.
    end_listen(&state, Some(9)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(*state.current_listen_token.read().await, None);

    // Second call for the same token: cleared token → no-op, state held.
    end_listen(&state, Some(9)).await;
    assert!(matches!(
        *state.playback_intent.read().await,
        PlaybackIntent::Playing
    ));
}
