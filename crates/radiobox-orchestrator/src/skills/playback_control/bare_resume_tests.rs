//! Voice bare "resume" on the BBC (`.scratch/bbc-resume-after-pause/01`):
//! a warm on-demand session is unpaused in place — never re-resolved by the
//! now-playing title.

use radiobox_voice::skill::IntentVia;
use radiobox_voice::PlaybackAction;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::tests_common::{bbc_ctx_with_resolver, resolved};
use crate::resolve::contract;
use crate::server::{BbcContentKind, LastBbc};
use crate::spotify::Provider;

#[tokio::test]
async fn voice_bare_resume_warm_on_demand_unpauses() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .up_to_n_times(1)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-on-demand")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .expect(0)
        .mount(&resolver)
        .await;

    let ctx = bbc_ctx_with_resolver(resolver.uri());
    ctx.state
        .playback
        .update_now_playing(|np| {
            np.title = Some("Episode Title".to_string());
            np.tier = Some("tier1".to_string());
        })
        .await;
    ctx.state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "Episode Title".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: Some("The Food Programme".to_string()),
        })
        .await;

    let outcome = dispatch_playback(&ctx, &resolved(PlaybackAction::Resume), IntentVia::Regex)
        .await
        .expect("bare resume ok");
    assert_eq!(outcome.result["playback"]["state"], "playing");
    assert_eq!(outcome.result["action"], "resume");
}

/// Bare "resume" under Spotify resumes Spotify (PUT /v1/me/player/play) and
/// leaves `current_provider` on Spotify — no switch back to the BBC.
// spec: playback/bare-resume-does-not-switch-the-provider
#[tokio::test]
async fn voice_bare_resume_under_spotify_resumes_spotify_and_keeps_provider() {
    let dir = tempfile::TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    let ctx = super::tests_common::spotify_ctx(&dir, &accounts, &api).await;
    assert_eq!(ctx.state.playback.current_provider().await, Provider::Spotify);

    let outcome = dispatch_playback(&ctx, &resolved(PlaybackAction::Resume), IntentVia::Regex)
        .await
        .expect("bare resume under Spotify ok");
    assert_eq!(outcome.result["source"], "spotify");
    assert_eq!(outcome.result["action"], "resume");
    assert_eq!(outcome.result["state"], "playing");
    assert_eq!(
        ctx.state.playback.current_provider().await,
        Provider::Spotify,
        "bare resume must not switch the provider"
    );
    api.verify().await;
}
