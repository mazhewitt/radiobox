//! Row H, orchestrator half (`openspec/changes/resolver-playback-pause-and-respawn-fixes`,
//! tasks 8.4–8.5; `playback` delta "A voice seek ends with playback playing").
//!
//! A successful voice seek (`seek_relative`, `back_to_live`, `restart`) ends
//! with the current provider playing: the voice adapter records `Playing` and
//! resumes through the listen window's provider-aware path (`/unpause` on the
//! resolver, the Web API resume on Spotify). A refused or failed seek resumes
//! nothing and leaves the intent as it was. Driven through `dispatch_playback`
//! (the skill's public dispatch) against a wiremock resolver whose bodies come
//! from `contracts/resolver`, and a wiremock Spotify Web API.

use std::sync::Arc;

use radiobox_voice::skill::IntentVia;
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::tests_common::{bbc_ctx_with_resolver, config_with_resolver};
use crate::conversation::PlaybackIntent;
use crate::resolve::{contract, ContractExt, Programme, Schedule};
use crate::server::ServerState;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyClient};

// ── Harness ──────────────────────────────────────────────────────────────────

fn cmd(action: PlaybackAction, heard: &str) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(action),
        heard_text: heard.to_string(),
    }
}

fn seek_cmd(delta_s: i32) -> ResolvedCommand {
    cmd(PlaybackAction::SeekRelative { delta_s }, "seek")
}

/// A BBC context on a wiremock resolver answering `GET /state` with
/// `state_body` and `POST /unpause` with the resolver's real reply.
async fn bbc(state_body: Value) -> (MockServer, OrchestratorContext) {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(state_body))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .mount(&resolver)
        .await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());
    (resolver, ctx)
}

async fn mount_seek(resolver: &MockServer, status: u16, body: Value) {
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .expect(1)
        .mount(resolver)
        .await;
}

/// Put the currently airing programme (started 10 minutes ago) into the
/// schedule cache, so a live restart finds it without a `/schedules` call.
async fn seed_airing_programme(ctx: &OrchestratorContext, station: &str) {
    let now = chrono::Utc::now();
    let schedule = Schedule {
        programmes: vec![Programme {
            pid: "m000abc".to_string(),
            title: "PM".to_string(),
            start_time: now - chrono::Duration::minutes(10),
            end_time: now + chrono::Duration::minutes(50),
        }],
    };
    ctx.state
        .schedule_cache
        .write()
        .await
        .insert(station.to_string(), now.date_naive(), schedule);
}

/// `"<METHOD> <path>"` for every request `server` has seen, in order.
pub(super) async fn requests(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect()
}

/// The seek was sent, exactly one `/unpause` followed it, and the intent is
/// `Playing`.
async fn assert_resumed_after_seek(resolver: &MockServer, ctx: &OrchestratorContext) {
    let seen = requests(resolver).await;
    let seek_at = seen
        .iter()
        .position(|r| r == "POST /seek")
        .unwrap_or_else(|| panic!("no POST /seek: {seen:?}"));
    let unpauses: Vec<usize> = seen
        .iter()
        .enumerate()
        .filter(|(_, r)| *r == "POST /unpause")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        unpauses.len(),
        1,
        "a successful voice seek sends exactly one /unpause: {seen:?}"
    );
    assert!(
        unpauses[0] > seek_at,
        "the /unpause follows the seek: {seen:?}"
    );
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
}

/// No `/unpause`, and the intent is what it was before the dispatch.
async fn assert_nothing_resumed(
    resolver: &MockServer,
    ctx: &OrchestratorContext,
    before: PlaybackIntent,
) {
    let seen = requests(resolver).await;
    assert!(
        seen.iter().all(|r| r != "POST /unpause"),
        "a refused or failed seek sends no /unpause: {seen:?}"
    );
    assert_eq!(
        ctx.state.conversation.intent().await,
        before,
        "a refused or failed seek leaves the intent unchanged"
    );
}

/// The user paused (or stopped) before the seek.
async fn user_paused(ctx: &OrchestratorContext) -> PlaybackIntent {
    ctx.state.conversation.note_user_stopped().await;
    PlaybackIntent::UserStopped
}

// ── BBC: a successful seek resumes ───────────────────────────────────────────

// spec: playback/a-voice-rewind-while-a-stall-s-recovery-respawn-is-held-plays-from-the-new-position
#[tokio::test]
async fn on_demand_seek_resumes_a_paused_episode() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(&resolver, 200, contract("seek/on-demand")).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "seeked");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn on_demand_seek_clamped_at_the_start_resumes() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/on-demand")
            .with_field("position_s", json!(0))
            .with_field("clamped", json!("begin")),
    )
    .await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-3600), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "clamped_begin");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn on_demand_seek_clamped_at_the_end_resumes() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/on-demand")
            .with_field("position_s", json!(1678))
            .with_field("clamped", json!("end")),
    )
    .await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(3600), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "clamped_end");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn live_rewind_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 200, contract("seek/rewind-from-live")).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-300), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "seeked");
    assert_eq!(out.result["kind"], "live");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn live_forward_within_the_buffer_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 200, contract("seek/within-buffer")).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(30), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "seeked");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn live_forward_past_the_edge_swaps_to_live_and_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/within-buffer").with_field("status", json!("swapped_to_live")),
    )
    .await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(600), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["status"], "swapped_to_live");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

// spec: playback/back-to-live-from-a-paused-rewind-ends-playing
#[tokio::test]
async fn back_to_live_with_a_swap_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 200, contract("seek/live-edge")).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::BackToLive, "back to live"),
        IntentVia::Regex,
    )
    .await
    .expect("back to live succeeds");
    assert_eq!(out.result["swapped"], true);
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn back_to_live_already_on_master_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/live-edge").with_field("swapped", json!(false)),
    )
    .await;
    user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::BackToLive, "back to live"),
        IntentVia::Regex,
    )
    .await
    .expect("back to live succeeds");
    assert_eq!(out.result["swapped"], false);
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn restart_on_demand_resumes() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(&resolver, 200, contract("seek/absolute")).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect("restart succeeds");
    assert_eq!(out.result["kind"], "on_demand");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

#[tokio::test]
async fn restart_live_resumes() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/rewind-from-live").with_field("rewound_s", json!(600)),
    )
    .await;
    seed_airing_programme(&ctx, "bbc_radio_fourfm").await;
    user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect("restart succeeds");
    assert_eq!(out.result["kind"], "live");
    assert_eq!(out.result["programme_title"], "PM");
    assert_resumed_after_seek(&resolver, &ctx).await;
}

/// A failed resume is logged, not a failed turn.
#[tokio::test]
async fn a_failed_resume_does_not_fail_the_seek() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&resolver)
        .await;
    mount_seek(&resolver, 200, contract("seek/on-demand")).await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());

    let out = dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("the seek itself succeeded, so the turn succeeds");
    assert_eq!(out.result["status"], "seeked");
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
}

// ── BBC: a refused or failed seek does not resume ────────────────────────────

#[tokio::test]
async fn nothing_playing_does_not_resume() {
    let (resolver, ctx) = bbc(contract("state/idle")).await;
    let before = user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("refusal envelope");
    assert_eq!(out.result["status"], "nothing_playing");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

// spec: playback/a-refused-seek-does-not-resume
#[tokio::test]
async fn a_rewind_past_the_buffer_does_not_resume() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 200, contract("seek/rewind-out-of-buffer")).await;
    let before = user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-7200), IntentVia::Regex)
        .await
        .expect("refusal envelope");
    assert_eq!(out.result["status"], "rewind_out_of_buffer");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

#[tokio::test]
async fn forward_at_the_live_edge_does_not_resume() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(
        &resolver,
        200,
        contract("seek/within-buffer").with_field("status", json!("at_live_edge")),
    )
    .await;
    let before = user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(30), IntentVia::Regex)
        .await
        .expect("refusal envelope");
    assert_eq!(out.result["status"], "at_live_edge");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

#[tokio::test]
async fn a_resolver_seek_error_does_not_resume() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(&resolver, 502, contract("errors/upstream_bad")).await;
    let before = user_paused(&ctx).await;

    dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect_err("a resolver seek error fails the turn");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

#[tokio::test]
async fn a_failed_back_to_live_does_not_resume() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 502, contract("errors/upstream_bad")).await;
    let before = user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::BackToLive, "back to live"),
        IntentVia::Regex,
    )
    .await
    .expect("refusal envelope");
    assert_eq!(out.result["status"], "resolver_unavailable");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

#[tokio::test]
async fn a_live_restart_past_the_buffer_does_not_resume() {
    let (resolver, ctx) =
        bbc(contract("state/playing-live").with_field("state", json!("paused"))).await;
    mount_seek(&resolver, 200, contract("seek/rewind-out-of-buffer")).await;
    seed_airing_programme(&ctx, "bbc_radio_fourfm").await;
    let before = user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect("refusal envelope");
    assert_eq!(out.result["status"], "rewind_out_of_buffer");
    assert_nothing_resumed(&resolver, &ctx, before).await;
}

// ── BBC: a failed live seek is a failure, not "out of buffer" ────────────────
//
// Prod 2026-11-03 16:45 (turn 85cf05ec): "rewind 5 minutes" on live Radio 4,
// the resolver's master→shim swap failed (`ok:false kind:internal`), and the
// box said "can't rewind that far on live radio" — every `ok:false` was read
// as out-of-buffer. Spec: playback "A failed live seek is reported as a
// failure, not as out of buffer" (live-rewind-lands-on-target).

fn assert_resolver_seek_failed(failure: &radiobox_voice::skill::SkillFailure) {
    assert!(
        failure.message.starts_with("resolver_seek_failed:"),
        "expected a resolver_seek_failed failure, got: {}",
        failure.message
    );
}

#[tokio::test]
async fn a_live_rewind_whose_swap_failed_is_a_seek_failure_not_out_of_buffer() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;

    let failure = dispatch_playback(&ctx, &seek_cmd(-300), IntentVia::Regex)
        .await
        .expect_err("a failed swap fails the turn, it is not a refusal");
    assert_resolver_seek_failed(&failure);
}

#[tokio::test]
async fn a_live_forward_whose_swap_failed_is_a_seek_failure_not_out_of_buffer() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;

    let failure = dispatch_playback(&ctx, &seek_cmd(600), IntentVia::Regex)
        .await
        .expect_err("a failed swap fails the turn, it is not a refusal");
    assert_resolver_seek_failed(&failure);
}

#[tokio::test]
async fn a_live_restart_whose_swap_failed_is_a_seek_failure_not_out_of_buffer() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;
    seed_airing_programme(&ctx, "bbc_radio_fourfm").await;

    let failure = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect_err("a failed swap fails the turn, it is not a refusal");
    assert_resolver_seek_failed(&failure);
}

/// A context on `resolver` whose TTS goes to a wiremock `/speak` that expects
/// `said` exactly once and "can't rewind that far" never — the only way to
/// observe what the box SAID (cf. bbc_tests `ctx_with_tts`).
async fn ctx_speaking(resolver: &MockServer, said: &str) -> (MockServer, OrchestratorContext) {
    let tts = MockServer::start().await;
    let spoke = json!({ "audio_out": "speaker", "duration_ms": 1, "chars": 30 });
    Mock::given(method("POST"))
        .and(path("/speak"))
        .and(body_partial_json(json!({ "text": said })))
        .respond_with(ResponseTemplate::new(200).set_body_json(spoke.clone()))
        .expect(1)
        .mount(&tts)
        .await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .and(body_partial_json(
            json!({ "text": "can't rewind that far on live radio" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(spoke))
        .expect(0)
        .mount(&tts)
        .await;
    let mut cfg = config_with_resolver(resolver.uri());
    cfg.tts_enabled = true;
    cfg.tts_url = tts.uri();
    let ctx = OrchestratorContext::new(ServerState::new(cfg).expect("state"));
    (tts, ctx)
}

#[tokio::test]
async fn a_live_rewind_whose_swap_failed_says_it_couldnt_seek() {
    let (resolver, _) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;
    let (tts, ctx) = ctx_speaking(&resolver, "Sorry, I couldn't seek right now.").await;

    dispatch_playback(&ctx, &seek_cmd(-300), IntentVia::Regex)
        .await
        .expect_err("a failed swap fails the turn");
    // The mocks' `.expect` counts are checked on drop.
    drop(tts);
}

#[tokio::test]
async fn a_live_restart_whose_swap_failed_says_it_couldnt_restart() {
    let (resolver, _) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;
    let (tts, ctx) = ctx_speaking(&resolver, "Sorry, I couldn't restart that.").await;
    seed_airing_programme(&ctx, "bbc_radio_fourfm").await;

    dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect_err("a failed swap fails the turn");
    drop(tts);
}

#[tokio::test]
async fn a_back_to_live_whose_swap_failed_keeps_its_seek_failed_refusal() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek(&resolver, 200, contract("seek/internal-error")).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::BackToLive, "back to live"),
        IntentVia::Regex,
    )
    .await
    .expect("refusal envelope");
    assert_eq!(out.result["status"], "seek_failed");
}

// ── BBC: the listen window ───────────────────────────────────────────────────

/// Scenario "An in-stream voice seek during the listen window ends playing":
/// the wake paused the episode (the resolver answers `paused`), the in-stream
/// seek keeps mpv paused, and the turn must still end playing.
// spec: playback/an-in-stream-voice-seek-during-the-listen-window-ends-playing
#[tokio::test]
async fn an_in_stream_seek_during_the_listen_window_ends_playing() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    mount_seek(&resolver, 200, contract("seek/on-demand")).await;
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let token = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    state.conversation.complete(&state, Some(token)).await;

    assert_resumed_after_seek(&resolver, &ctx).await;
}

/// Poll until `server` has seen `request` (`"<METHOD> <path>"`).
pub(super) async fn wait_for_request(server: &MockServer, request: &str) {
    for _ in 0..400 {
        if requests(server).await.iter().any(|r| r == request) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("{request} never arrived: {:?}", requests(server).await);
}

/// A barge-in: the user wakes the box again while the seek is in flight.
/// `/listening/start` begins a new turn and a new listen window (and pauses
/// the resolver, queued behind the seek). The superseded turn's seek must not
/// resume: its `/unpause` would run after the new wake's `/pause` and play the
/// programme over the new utterance. The new window owes the resume and sends
/// it when it ends.
// spec: playback/a-voice-seek-that-lands-after-a-new-wake-leaves-the-new-wake-s-pause
#[tokio::test]
async fn a_seek_that_lands_after_a_barge_in_wake_leaves_the_new_wake_paused() {
    let (resolver, ctx) = bbc(contract("state/paused")).await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(contract("seek/on-demand"))
                .set_delay(std::time::Duration::from_millis(300)),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let first_epoch = state.conversation.begin_turn().await;
    let first_token = state.conversation.start(&state).await;

    let resolver = Arc::new(resolver);
    let barge_in = {
        let (state, resolver) = (state.clone(), resolver.clone());
        tokio::spawn(async move {
            wait_for_request(&resolver, "POST /seek").await;
            state.conversation.begin_turn().await;
            state.conversation.start(&state).await
        })
    };

    crate::conversation::with_turn_epoch(async {
        crate::conversation::set_turn_epoch(first_epoch);
        dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
            .await
            .expect("seek succeeds");
    })
    .await;
    let second_token = barge_in.await.expect("barge-in task");
    // The superseded turn's /listen ends under its own (stale) token.
    state.conversation.complete(&state, Some(first_token)).await;

    let seen = requests(&resolver).await;
    assert!(
        seen.iter().all(|r| r != "POST /unpause"),
        "a seek superseded by a barge-in wake sends no /unpause: {seen:?}"
    );
    assert!(
        matches!(
            state.conversation.intent().await,
            PlaybackIntent::ListenDucked { .. }
        ),
        "the new wake still owes the resume"
    );

    // The new wake's window ends: it resumes, once.
    state
        .conversation
        .complete(&state, Some(second_token))
        .await;
    let seen = requests(&resolver).await;
    assert_eq!(
        seen.iter().filter(|r| *r == "POST /unpause").count(),
        1,
        "the new wake's window sends the one /unpause: {seen:?}"
    );
}

/// The listen window ends (the listen watchdog, a `/listening/cancel`) while
/// the seek's resume is in flight. The seek recorded `Playing` before it
/// resumed, so the window no longer owes a resume: one `/unpause`, not two.
#[tokio::test]
async fn a_listen_window_ending_during_the_seek_resume_does_not_resume_again() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(contract("unpause/playing"))
                .set_delay(std::time::Duration::from_millis(300)),
        )
        .mount(&resolver)
        .await;
    mount_seek(&resolver, 200, contract("seek/on-demand")).await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let epoch = state.conversation.begin_turn().await;
    let token = state.conversation.start(&state).await;

    let resolver = Arc::new(resolver);
    let window_ends = {
        let (state, resolver) = (state.clone(), resolver.clone());
        tokio::spawn(async move {
            wait_for_request(&resolver, "POST /unpause").await;
            state.conversation.complete(&state, Some(token)).await;
        })
    };

    crate::conversation::with_turn_epoch(async {
        crate::conversation::set_turn_epoch(epoch);
        dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
            .await
            .expect("seek succeeds");
    })
    .await;
    window_ends.await.expect("window-end task");

    assert_resumed_after_seek(&resolver, &ctx).await;
}

// ── Spotify ──────────────────────────────────────────────────────────────────

/// A Spotify-provider context whose Web API is `api` and whose resolver is a
/// live wiremock (`dry_run` off), so a stray resolver `/unpause` is observed
/// rather than short-circuited.
pub(super) async fn spotify(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    resolver: &MockServer,
) -> OrchestratorContext {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state user-read-currently-playing",
        }))
        .unwrap(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(accounts)
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
        })))
        .mount(api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "progress_ms": 60000,
            "item": { "name": "Track", "duration_ms": 180000, "artists": [{"name": "Artist"}] }
        })))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;

    let base = ServerState::new(config_with_resolver(resolver.uri())).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    inner.playback.seed_provider_for_test(Provider::Spotify);
    OrchestratorContext::new(Arc::new(inner))
}

async fn mount_spotify_seek(api: &MockServer, status: u16) {
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .respond_with(ResponseTemplate::new(status))
        .expect(1)
        .mount(api)
        .await;
}

/// The Spotify seek (`seek_path`) was sent and exactly one Web API resume
/// followed it; the resolver saw nothing.
pub(super) async fn assert_spotify_resumed(
    api: &MockServer,
    resolver: &MockServer,
    seek_path: &str,
) {
    let seen = requests(api).await;
    let seek_at = seen
        .iter()
        .position(|r| r == seek_path)
        .unwrap_or_else(|| panic!("no {seek_path}: {seen:?}"));
    let plays: Vec<usize> = seen
        .iter()
        .enumerate()
        .filter(|(_, r)| *r == "PUT /v1/me/player/play")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(plays.len(), 1, "exactly one Spotify resume: {seen:?}");
    assert!(plays[0] > seek_at, "the resume follows the seek: {seen:?}");
    assert_eq!(
        requests(resolver).await,
        Vec::<String>::new(),
        "Spotify seeks never touch the resolver"
    );
}

#[tokio::test]
async fn spotify_seek_resumes_through_the_web_api() {
    let (dir, accounts, api, resolver) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_spotify_seek(&api, 204).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["provider"], "spotify");
    assert_spotify_resumed(&api, &resolver, "PUT /v1/me/player/seek").await;
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
}

#[tokio::test]
async fn spotify_restart_resumes_through_the_web_api() {
    let (dir, accounts, api, resolver) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_spotify_seek(&api, 204).await;
    user_paused(&ctx).await;

    let out = dispatch_playback(
        &ctx,
        &cmd(PlaybackAction::Restart, "restart"),
        IntentVia::Regex,
    )
    .await
    .expect("restart succeeds");
    assert_eq!(out.result["provider"], "spotify");
    assert_spotify_resumed(&api, &resolver, "PUT /v1/me/player/seek").await;
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
}

#[tokio::test]
async fn a_failed_spotify_seek_does_not_resume() {
    let (dir, accounts, api, resolver) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_spotify_seek(&api, 404).await;
    let before = user_paused(&ctx).await;

    dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect_err("no active Spotify session fails the turn");
    let seen = requests(&api).await;
    assert!(
        seen.iter().all(|r| r != "PUT /v1/me/player/play"),
        "a failed Spotify seek sends no resume: {seen:?}"
    );
    assert_eq!(requests(&resolver).await, Vec::<String>::new());
    assert_eq!(ctx.state.conversation.intent().await, before);
}

/// Scenario "A voice seek on Spotify during the listen window ends playing".
// spec: playback/a-voice-seek-on-spotify-during-the-listen-window-ends-playing
#[tokio::test]
async fn a_spotify_seek_during_the_listen_window_ends_playing() {
    let (dir, accounts, api, resolver) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    );
    let ctx = spotify(&dir, &accounts, &api, &resolver).await;
    mount_spotify_seek(&api, 204).await;
    let state = ctx.state.clone();

    state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;
    let token = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    state.conversation.complete(&state, Some(token)).await;

    assert_spotify_resumed(&api, &resolver, "PUT /v1/me/player/seek").await;
    assert_eq!(state.conversation.intent().await, PlaybackIntent::Playing);
}

// ── seek_relative: request body, envelope and spoken phrase ─────────────────
//
// Each test pins the exact `/seek` body the orchestrator sends (the mock only
// answers a matching body, `.expect(1)` checked on drop), the envelope status
// and the corrective phrase handed back as the envelope's confirmation.

/// `POST /seek` answered with `reply` only when the body contains `sent`.
async fn mount_seek_matching(resolver: &MockServer, sent: Value, reply: Value) {
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_partial_json(sent))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .expect(1)
        .mount(resolver)
        .await;
}

fn spoken(out: &radiobox_voice::skill::SkillOutcome) -> String {
    out.confirmation
        .as_ref()
        .expect("a spoken confirmation")
        .text
        .clone()
}

// spec: playback/seek-relative-1800-while-playing-bbc-live-in-rewound-mode-past-the-buffer
#[tokio::test]
async fn seek_relative_rewind_past_the_live_buffer_refuses_and_says_so() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek_matching(
        &resolver,
        json!({ "position_s": 1800, "mode": "relative_back_from_live" }),
        contract("seek/rewind-out-of-buffer").with_field(
            "error",
            json!({ "kind": "seek_out_of_buffer", "buffered_s": 600 }),
        ),
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(-1800), IntentVia::Regex)
        .await
        .expect("an ok:true refusal envelope");
    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["status"], "rewind_out_of_buffer");
    assert_eq!(spoken(&out), "can't rewind that far on live radio");
    drop(resolver);
}

// spec: playback/seek-relative-60-while-playing-a-bbc-podcast-near-the-end-clamps-and-speaks-end-phrasing
#[tokio::test]
async fn seek_relative_forward_near_the_episode_end_clamps_and_names_the_episode() {
    let (resolver, ctx) = bbc(contract("state/playing-on-demand")
        .with_field("duration", json!(1800))
        .with_field("mediaTime", json!(1750)))
    .await;
    mount_seek_matching(
        &resolver,
        json!({ "delta_s": 60, "mode": "relative_on_demand" }),
        contract("seek/on-demand")
            .with_field("position_s", json!(1798))
            .with_field("clamped", json!("end")),
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(60), IntentVia::Regex)
        .await
        .expect("seek succeeds");
    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["status"], "clamped_end");
    assert_eq!(out.result["position_s"], 1798);
    assert_eq!(spoken(&out), "at the end of More or Less");
    drop(resolver);
}

// spec: playback/seek-relative-60-while-playing-bbc-live-at-live-edge-is-a-polite-refusal
#[tokio::test]
async fn seek_relative_forward_at_the_live_edge_politely_refuses() {
    let (resolver, ctx) = bbc(contract("state/playing-live")).await;
    mount_seek_matching(
        &resolver,
        json!({ "delta_s": 60, "mode": "relative_within_buffer" }),
        contract("seek/within-buffer").with_field("status", json!("at_live_edge")),
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(60), IntentVia::Regex)
        .await
        .expect("an ok:true refusal envelope");
    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["status"], "at_live_edge");
    assert_eq!(spoken(&out), "already at the end");
    drop(resolver);
}

// spec: playback/seek-relative-with-nothing-playing-returns-nothing-playing-refusal
#[tokio::test]
async fn seek_relative_with_nothing_playing_refuses_without_seeking() {
    let (resolver, ctx) = bbc(contract("state/idle")).await;
    assert_ne!(
        ctx.state.playback.current_provider().await,
        Provider::Spotify
    );

    let out = dispatch_playback(&ctx, &seek_cmd(-30), IntentVia::Regex)
        .await
        .expect("an ok:true refusal envelope");
    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["status"], "nothing_playing");
    assert_eq!(spoken(&out), "nothing's playing to seek");
    assert!(
        requests(&resolver).await.iter().all(|r| r != "POST /seek"),
        "nothing playing sends no seek"
    );
}
