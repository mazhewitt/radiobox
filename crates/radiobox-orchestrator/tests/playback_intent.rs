//! State-machine tests for the duck/resume window — the canonical home of
//! the `PlaybackIntent` transitions. Filename retained for git history; the
//! enum and helpers themselves now live in `crate::conversation` (the
//! `Conversation` entity that absorbed the former `ListenWindow`).

mod http_common;

use http_common::*;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;

#[tokio::test]
async fn idle_to_playing() {
    let state = ServerState::new(test_config()).expect("state");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
}

#[tokio::test]
async fn play_clears_user_stopped() {
    let state = ServerState::new(test_config()).expect("state");
    state.conversation.note_user_stopped().await;
    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
}

#[tokio::test]
async fn listen_ducked_only_from_playing() {
    let state = ServerState::new(test_config()).expect("state");

    // Idle → start mints a token, but intent stays Idle (no ListenDucked
    // transition when prior wasn't Playing).
    let _ = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
    state.conversation.cancel(&state, None).await;

    // UserStopped → start preserves UserStopped.
    state.conversation.note_user_stopped().await;
    let _ = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));
    state.conversation.cancel(&state, None).await;

    // Playing → ListenDucked, recording the provider currently in
    // ownership.
    *state.current_provider.write().await = Provider::Spotify;
    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    let token = state.conversation.start(&state).await;
    let intent = state.conversation.intent().await;
    match intent {
        PlaybackIntent::ListenDucked { prior, token: t } => {
            assert!(matches!(prior.provider, Provider::Spotify));
            assert_eq!(t, token);
        }
        other => panic!("expected ListenDucked, got {:?}", other),
    }
}

#[tokio::test]
async fn end_listen_user_stopped_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    // Arm an active window in UserStopped (start preserves the intent).
    state.conversation.note_user_stopped().await;
    let token = state.conversation.start(&state).await;

    state.conversation.cancel(&state, Some(token)).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));
    // The active-window claim clears the token; subsequent calls become
    // explicit no-ops by token mismatch.
    assert_eq!(state.conversation.current().await, None);
}

#[tokio::test]
async fn end_listen_idle_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    let token = state.conversation.start(&state).await;

    state.conversation.cancel(&state, Some(token)).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
    assert_eq!(state.conversation.current().await, None);
}

#[tokio::test]
async fn end_listen_stale_token_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let token = state.conversation.start(&state).await;

    // Stale token — current is `token`, caller passes a different
    // number → no-op.
    state
        .conversation
        .cancel(&state, Some(token.wrapping_add(1)))
        .await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(state.conversation.current().await, Some(token));
}

#[tokio::test]
async fn end_listen_no_active_window_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    // No window armed. cancel(None) treats this as "no active window to
    // end" — no resume, no state change.
    state.conversation.cancel(&state, None).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
}

#[tokio::test]
async fn end_listen_playing_is_noop() {
    // If a Play-shaped skill transitioned to Playing during the listen
    // window (replacing whatever was previously ducked), end-of-listen
    // sees Playing and does not issue an additional resume.
    let state = ServerState::new(test_config()).expect("state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let token = state.conversation.start(&state).await;
    // Skill dispatch during the window:
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    state.conversation.cancel(&state, Some(token)).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(state.conversation.current().await, None);
}

#[tokio::test]
async fn end_listen_second_call_for_same_token_is_noop() {
    let state = ServerState::new(test_config()).expect("state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let token = state.conversation.start(&state).await;

    // First call: resume attempt runs (it fails silently against the
    // test resolver), state transitions to Playing, token cleared.
    state.conversation.cancel(&state, Some(token)).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(state.conversation.current().await, None);

    // Second call for the same token: cleared token → no-op, state held.
    state.conversation.cancel(&state, Some(token)).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
}
