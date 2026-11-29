//! `.scratch/spotify-skip/01`: a successful voice skip on Spotify ends with
//! Spotify playing. The wake paused Spotify for the mic and the Web API's
//! `next`/`previous` does not resume a paused device, so the skip resumes it
//! (once) the way a voice seek does, gated on the turn's epoch.

use std::sync::Arc;

use radiobox_voice::skill::IntentVia;
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::seek_resume_tests::{assert_spotify_resumed, requests, spotify, wait_for_request};
use crate::conversation::PlaybackIntent;
use crate::spotify::Provider;

fn skip_cmd(action: PlaybackAction) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(action),
        heard_text: "skip".to_string(),
    }
}

async fn mount_skip(api: &MockServer, skip_path: &str, delay_ms: u64) {
    Mock::given(method("POST"))
        .and(path(skip_path))
        .respond_with(
            ResponseTemplate::new(204).set_delay(std::time::Duration::from_millis(delay_ms)),
        )
        .expect(1)
        .mount(api)
        .await;
}

async fn servers() -> (TempDir, MockServer, MockServer, MockServer) {
    (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    )
}

/// The wake paused Spotify (`ListenDucked`); the skip lands, resumes once,
/// and the end of the listen window sends no second resume.
async fn wake_paused_skip_resumes_once(action: PlaybackAction, skip_path: &str) {
    let (dir, accounts, api, resolver) = servers().await;
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_skip(&api, skip_path, 0).await;
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    let epoch = state.conversation.begin_turn().await;
    let token = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    crate::conversation::with_turn_epoch(async {
        crate::conversation::set_turn_epoch(epoch);
        dispatch_playback(&ctx, &skip_cmd(action), IntentVia::Regex)
            .await
            .expect("skip succeeds");
    })
    .await;
    state.conversation.complete(&state, Some(token)).await;

    assert_spotify_resumed(&api, &resolver, &format!("POST {skip_path}")).await;
    assert_eq!(state.conversation.intent().await, PlaybackIntent::Playing);
}

// spec-pending (link on archive of openspec/changes/spotify-skip-resumes-playback): spotify-playback/a-skip-resumes-playback-that-the-wake-paused
#[tokio::test]
async fn spotify_next_after_a_wake_pause_resumes_once() {
    wake_paused_skip_resumes_once(PlaybackAction::Next, "/v1/me/player/next").await;
}

// spec-pending (link on archive of openspec/changes/spotify-skip-resumes-playback): spotify-playback/a-skip-resumes-playback-that-the-wake-paused
#[tokio::test]
async fn spotify_previous_after_a_wake_pause_resumes_once() {
    wake_paused_skip_resumes_once(PlaybackAction::Previous, "/v1/me/player/previous").await;
}

/// A barge-in wake begins while the skip is in flight. The superseded turn
/// sends no resume; the new wake's window owes it and sends it once.
// spec-pending (link on archive of openspec/changes/spotify-skip-resumes-playback): spotify-playback/a-skip-superseded-by-a-new-wake-does-not-resume
#[tokio::test]
async fn a_skip_superseded_by_a_new_wake_does_not_resume() {
    let (dir, accounts, api, resolver) = servers().await;
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_skip(&api, "/v1/me/player/next", 300).await;
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    let first_epoch = state.conversation.begin_turn().await;
    let first_token = state.conversation.start(&state).await;

    let api = Arc::new(api);
    let barge_in = {
        let (state, api) = (state.clone(), api.clone());
        tokio::spawn(async move {
            wait_for_request(&api, "POST /v1/me/player/next").await;
            state.conversation.begin_turn().await;
            state.conversation.start(&state).await
        })
    };

    crate::conversation::with_turn_epoch(async {
        crate::conversation::set_turn_epoch(first_epoch);
        dispatch_playback(&ctx, &skip_cmd(PlaybackAction::Next), IntentVia::Regex)
            .await
            .expect("skip succeeds");
    })
    .await;
    let second_token = barge_in.await.expect("barge-in task");
    state.conversation.complete(&state, Some(first_token)).await;

    let seen = requests(&api).await;
    assert!(
        seen.iter().all(|r| r != "PUT /v1/me/player/play"),
        "a skip superseded by a new wake sends no resume: {seen:?}"
    );
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    state
        .conversation
        .complete(&state, Some(second_token))
        .await;
    let seen = requests(&api).await;
    assert_eq!(
        seen.iter()
            .filter(|r| *r == "PUT /v1/me/player/play")
            .count(),
        1,
        "the new wake's window sends the one resume: {seen:?}"
    );
}

/// "stop", then "skip": the skip starts playback.
// spec-pending (link on archive of openspec/changes/spotify-skip-resumes-playback): spotify-playback/a-skip-after-stop-starts-playback
#[tokio::test]
async fn spotify_next_after_stop_starts_playback() {
    let (dir, accounts, api, resolver) = servers().await;
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_skip(&api, "/v1/me/player/next", 0).await;
    ctx.state.conversation.note_user_stopped().await;

    dispatch_playback(&ctx, &skip_cmd(PlaybackAction::Next), IntentVia::Regex)
        .await
        .expect("skip succeeds");

    assert_spotify_resumed(&api, &resolver, "POST /v1/me/player/next").await;
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
}
