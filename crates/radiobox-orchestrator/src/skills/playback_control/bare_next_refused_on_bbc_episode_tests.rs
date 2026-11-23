//! Bare "next" / "previous" while a BBC on-demand programme is playing
//! (episode-navigation: the bare playback verbs keep the radio refusal; they
//! are not episode-stepping phrases).
//!
//! The utterance is routed through the PRODUCTION skill router so the claim
//! order (bare-stepping claim in the BBC skill vs the playback-control regex)
//! is exercised, and the resolver is a mock that records every request so
//! "playback is unaffected" is observed directly.

use radiobox_voice::skill::Utterance;
use tempfile::TempDir;
use wiremock::MockServer;

use crate::server::{BbcContentKind, LastBbc};
use crate::skills::{OrchestratorContext, RoutePath};
use crate::spotify::Provider;

/// More or Less (an on-demand BBC episode) is the current BBC item, with the
/// resolver pointed at `resolver_url`.
async fn ctx_with_more_or_less_playing(dir: &TempDir, resolver_url: String) -> OrchestratorContext {
    let cfg = crate::config::Config {
        resolver_url,
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: dir.path().join("spotify-token-unused.json"),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        reclaim_sentinel_path: dir.path().join("reclaim.request"),
        forcestop_sentinel_path: dir.path().join("forcestop.request"),
        ..crate::config::Config::test_default()
    };
    let ctx = OrchestratorContext::new(crate::server::ServerState::new(cfg).expect("state"));
    ctx.state.playback.switch_provider(Provider::Bbc).await;
    ctx.state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less \u{2014} Bare minimum".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m004".to_string()),
            programme_title: Some("More or Less".to_string()),
        })
        .await;
    ctx
}

// spec: episode-navigation/bare-next-and-previous-verbs-are-still-refused
#[tokio::test]
async fn bare_next_and_previous_on_a_playing_bbc_episode_speak_the_radio_refusal_and_touch_nothing() {
    for (text, wire) in [("next", "next"), ("previous", "previous")] {
        let dir = TempDir::new().expect("tempdir");
        // No mocks mounted: any resolver request is recorded (and 404s).
        let resolver = MockServer::start().await;
        let ctx = ctx_with_more_or_less_playing(&dir, resolver.uri()).await;

        let routed = ctx
            .state
            .skill_router
            .route_claimed(&ctx, &Utterance::text(text))
            .await
            .unwrap_or_else(|| panic!("no skill claimed {text:?}"));
        assert_eq!(routed.skill_id, "playback-control", "claimer of {text:?}");
        assert!(matches!(routed.route_path, RoutePath::Claimed));
        let outcome = routed
            .result
            .unwrap_or_else(|f| panic!("{text:?} dispatch failed: {f:?}"));

        // THEN the system speaks exactly the radio refusal ...
        let confirmation = outcome
            .confirmation
            .unwrap_or_else(|| panic!("{text:?} must speak the refusal"));
        assert_eq!(confirmation.text, "there's nothing to skip on the radio");
        assert_eq!(outcome.result["action"], wire);
        assert_eq!(outcome.result["status"], "not_supported_for_provider");
        assert_eq!(outcome.result["provider"], "bbc");

        // ... AND playback is unaffected: no request reached the resolver,
        // the provider is still BBC and the programme memory is unchanged.
        let requests = resolver.received_requests().await.unwrap_or_default();
        assert!(
            requests.is_empty(),
            "{text:?} must not touch playback, resolver saw: {:?}",
            requests
                .iter()
                .map(|r| format!("{} {}", r.method, r.url.path()))
                .collect::<Vec<_>>()
        );
        assert_eq!(ctx.state.playback.current_provider().await, Provider::Bbc);
        let last = ctx.state.playback.last_bbc().await.expect("BBC memory kept");
        assert_eq!(last.episode_pid.as_deref(), Some("m004"));
        assert!(matches!(last.kind, BbcContentKind::OnDemand));
    }
}
