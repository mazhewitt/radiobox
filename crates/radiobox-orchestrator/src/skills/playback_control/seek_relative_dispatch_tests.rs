//! `seek_relative` driven end to end through the voice dispatch: the exact
//! request the orchestrator sends (resolver `/seek` body, Spotify seek query),
//! the envelope it returns and what the box says. Resolver bodies come from
//! `contracts/resolver`; TTS goes to a wiremock `/speak` so the spoken
//! phrase is observed, not inferred.

use radiobox_voice::skill::IntentVia;
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{body_json, body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::tests_common::{config_with_resolver, spotify_ctx};
use crate::resolve::{contract, ContractExt};
use crate::server::ServerState;
use crate::skills::OrchestratorContext;

fn seek_cmd(delta_s: i32) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::SeekRelative { delta_s }),
        heard_text: "seek".to_string(),
    }
}

/// A BBC context whose resolver answers `GET /state` with `state_body`,
/// `POST /seek` with `seek_reply` only when the request body is exactly
/// `seek_body`, and whose TTS `/speak` expects `said` exactly once.
async fn bbc_speaking(
    state_body: Value,
    seek_body: Value,
    seek_reply: Value,
    said: &str,
) -> (MockServer, MockServer, OrchestratorContext) {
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
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_json(seek_body))
        .respond_with(ResponseTemplate::new(200).set_body_json(seek_reply))
        .expect(1)
        .mount(&resolver)
        .await;

    let tts = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .and(body_partial_json(json!({ "text": said })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "audio_out": "speaker", "duration_ms": 1, "chars": 20 }),
        ))
        .expect(1)
        .mount(&tts)
        .await;

    let mut cfg = config_with_resolver(resolver.uri());
    cfg.tts_enabled = true;
    cfg.tts_url = tts.uri();
    let ctx = OrchestratorContext::new(ServerState::new(cfg).expect("state"));
    (resolver, tts, ctx)
}

/// -300 on a podcast at 600 s: relative_on_demand body, the resolver lands
/// at 300 unclamped, the envelope carries the delta, the box says
/// "rewound 5 minutes" and nothing else.
// spec: playback/seek-relative-300-while-playing-a-bbc-podcast-at-600s
#[tokio::test]
async fn rewind_300_on_a_podcast_at_600_posts_relative_on_demand_and_says_rewound_5_minutes() {
    let (resolver, tts, ctx) = bbc_speaking(
        contract("state/playing-on-demand").with_field("mediaTime", json!(600)),
        json!({ "delta_s": -300, "mode": "relative_on_demand" }),
        contract("seek/on-demand").with_field("position_s", json!(300)),
        "rewound 5 minutes",
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(-300), IntentVia::Regex)
        .await
        .expect("seek succeeds");

    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["delta_s"], -300);
    assert_eq!(out.result["status"], "seeked");
    assert_eq!(out.result["kind"], "on_demand");
    assert_eq!(out.result["position_s"], 300);
    assert!(out.confirmation.is_none(), "no corrective phrase");
    drop(resolver);
    drop(tts);
}

/// -1800 on live radio at the live edge: relative_back_from_live with
/// position_s 1800 (the resolver swaps onto the shim), and the box says
/// "rewound 30 minutes".
// spec: playback/seek-relative-1800-while-playing-bbc-live-at-live-edge-swaps-to-shim
#[tokio::test]
async fn rewind_1800_on_live_at_the_edge_posts_relative_back_from_live_and_says_rewound_30_minutes(
) {
    let (resolver, tts, ctx) = bbc_speaking(
        contract("state/playing-live"),
        json!({ "position_s": 1800, "mode": "relative_back_from_live" }),
        contract("seek/rewind-from-live").with_field("rewound_s", json!(1800)),
        "rewound 30 minutes",
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(-1800), IntentVia::Regex)
        .await
        .expect("seek succeeds");

    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["delta_s"], -1800);
    assert_eq!(out.result["status"], "seeked");
    assert_eq!(out.result["kind"], "live");
    assert!(out.confirmation.is_none(), "no corrective phrase");
    drop(resolver);
    drop(tts);
}

/// +120 on the shim inside the buffer: relative_within_buffer body, the
/// resolver reports seeked with the new position, the box says
/// "forward 2 minutes".
// spec: playback/seek-relative-120-while-playing-bbc-live-in-rewound-mode-stays-within-buffer
#[tokio::test]
async fn forward_120_within_the_buffer_posts_relative_within_buffer_and_says_forward_2_minutes() {
    let (resolver, tts, ctx) = bbc_speaking(
        contract("state/playing-live"),
        json!({ "delta_s": 120, "mode": "relative_within_buffer" }),
        contract("seek/within-buffer").adding_field("position_s", json!(9_120)),
        "forward 2 minutes",
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(120), IntentVia::Regex)
        .await
        .expect("seek succeeds");

    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["delta_s"], 120);
    assert_eq!(out.result["status"], "seeked");
    assert_eq!(out.result["kind"], "live");
    assert_eq!(out.result["position_s"], 9_120);
    assert!(out.confirmation.is_none(), "no corrective phrase");
    drop(resolver);
    drop(tts);
}

/// +600 from 300 s behind: relative_within_buffer body, the resolver swaps
/// to live, and the confirmation corrects the predicted phrase to
/// "back at live".
// spec: playback/seek-relative-600-while-playing-bbc-live-in-rewound-mode-crosses-the-live-edge
#[tokio::test]
async fn forward_600_across_the_live_edge_posts_relative_within_buffer_and_says_back_at_live() {
    let (resolver, tts, ctx) = bbc_speaking(
        contract("state/playing-live"),
        json!({ "delta_s": 600, "mode": "relative_within_buffer" }),
        contract("seek/within-buffer").with_field("status", json!("swapped_to_live")),
        "forward 10 minutes",
    )
    .await;

    let out = dispatch_playback(&ctx, &seek_cmd(600), IntentVia::Regex)
        .await
        .expect("seek succeeds");

    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["delta_s"], 600);
    assert_eq!(out.result["status"], "swapped_to_live");
    assert_eq!(
        out.confirmation.expect("a corrective phrase").text,
        "back at live"
    );
    drop(resolver);
    drop(tts);
}

/// +30 at 195 s of a 200 s Spotify track: clamps to duration - 2000 ==
/// 198000, PUTs that to the librespot device, reports clamped_end and says
/// "at the end of <track title>".
// spec: playback/seek-relative-30-while-a-spotify-track-plays-near-the-end-clamps
#[tokio::test]
async fn spotify_forward_30_near_the_end_clamps_to_198000_and_says_at_the_end_of_the_track() {
    let (dir, accounts, api) = (
        TempDir::new().unwrap(),
        MockServer::start().await,
        MockServer::start().await,
    );
    Mock::given(method("GET"))
        .and(path("/v1/me/player/currently-playing"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "progress_ms": 195000,
            "item": { "name": "Blue in Green", "duration_ms": 200000, "artists": [{"name": "Miles Davis"}] }
        })))
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .and(query_param("position_ms", "198000"))
        .and(query_param("device_id", "dev-id"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;
    let ctx = spotify_ctx(&dir, &accounts, &api).await;

    let out = dispatch_playback(&ctx, &seek_cmd(30), IntentVia::Regex)
        .await
        .expect("seek succeeds");

    assert_eq!(out.result["action"], "seek_relative");
    assert_eq!(out.result["provider"], "spotify");
    assert_eq!(out.result["delta_s"], 30);
    assert_eq!(out.result["status"], "clamped_end");
    assert_eq!(out.result["position_s"], 198);
    assert_eq!(
        out.confirmation.expect("an end phrase").text,
        "at the end of Blue in Green"
    );
    drop(api);
}
