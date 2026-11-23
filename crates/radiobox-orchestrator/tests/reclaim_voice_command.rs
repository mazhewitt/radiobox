//! Integration coverage for the reclaim voice command's dispatch wiring
//! (reclaim-kitchen-spotify-speaker, spec scenario "Voice command surfaces
//! failure").
//!
//! The in-module unit tests in `skills/reclaim_speaker.rs` cover the claim
//! regex and the pure `reclaim_response` mapping, but nothing exercises
//! `ReclaimSpeakerSkill::dispatch` end-to-end through a real
//! `OrchestratorContext`. This test closes that gap: it builds a `ServerState`
//! with reclaim DISABLED (so `reclaim_kitchen_device` returns `None` without a
//! host trigger), dispatches the skill, and asserts it routes to the
//! offline-failure branch. It would fail if `dispatch_reclaim` were ever gutted
//! to unconditionally return a success `SkillOutcome`.

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, ReclaimSpeakerSkill};
use radiobox_voice::skill::{Claim, Skill, Utterance};

fn test_config() -> Config {
    Config {
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        // Reclaim disabled: reclaim_for short-circuits to None with no sentinel
        // write, so dispatch must take the offline-failure branch.
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim-voice.request"),
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/spotify-token-nonexistent-for-reclaim-voice.json",
        ),
        ..Config::test_default()
    }
}

#[tokio::test]
async fn reclaim_voice_command_dispatch_speaks_offline_when_reclaim_unavailable() {
    let state = ServerState::new(test_config()).expect("server state");
    let ctx = OrchestratorContext::new(state);

    let skill = ReclaimSpeakerSkill::new();
    let utt = Utterance::text("take back the kitchen speaker");

    // Sanity: the skill claims the utterance.
    assert!(
        skill.claim(&ctx, &utt).await.is_some(),
        "reclaim-speaker must claim 'take back the kitchen speaker'"
    );

    // Dispatch must route through reclaim_kitchen_device → None → offline
    // failure (NOT a success confirmation). A gutted dispatch that always
    // returned Ok would fail this assertion.
    let outcome = skill.dispatch(&ctx, &utt, Claim::empty()).await;
    let failure = outcome.expect_err("reclaim must fail when the device cannot be reclaimed");
    assert_eq!(
        failure.message, "reclaim_speaker_offline",
        "dispatch must take the offline branch when reclaim yields no device"
    );
    assert!(
        !failure.speak_error_on_failure,
        "the offline branch speaks its own error then returns a silent failure"
    );
}

// ── Full reclaim cycle against a wiremock Spotify + simulated host trigger ──

mod full_cycle {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use radiobox_orchestrator::config::Config;
    use radiobox_orchestrator::server::ServerState;
    use radiobox_orchestrator::skills::{OrchestratorContext, ReclaimSpeakerSkill};
    use radiobox_orchestrator::spotify::SpotifyClient;
    use radiobox_voice::skill::{Skill, Utterance};
    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn config(dir: &TempDir, tts_url: String, satellite_url: String) -> Config {
        Config {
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
            reclaim_enabled: true,
            reclaim_sentinel_path: dir.path().join("reclaim/reclaim.request"),
            reclaim_timeout_ms: 1_500,
            reclaim_poll_interval_ms: 20,
            reclaim_cooldown_ms: 50,
            tts_url,
            tts_enabled: true,
            tts_timeout_secs: 5,
            satellite_url,
            ..Config::test_default()
        }
    }

    struct Rig {
        dir: TempDir,
        api: MockServer,
        piper: MockServer,
        ctx: OrchestratorContext,
    }

    /// Context with a wiremock Spotify (accounts + Web API), a wiremock Piper
    /// and satellite, and a real `ReclaimClient` over temp sentinel files.
    async fn rig() -> Rig {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let piper = MockServer::start().await;
        let satellite = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT",
                "refresh_token": "RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true, "duration_ms": 1000, "audio_out": "default",
                "voice": "en_GB-northern_english_male-medium", "chars": 10,
            })))
            .mount(&piper)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&satellite)
            .await;

        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            json!({
                "refresh_token": "RT",
                "client_id": "test_client_id",
                "obtained_at": 0u64,
                "scopes": "user-modify-playback-state",
            })
            .to_string(),
        )
        .unwrap();
        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
        );

        let base = ServerState::new(config(&dir, piper.uri(), satellite.uri())).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc refs"));
        inner.spotify_client = spotify_client;
        let ctx = OrchestratorContext::new(Arc::new(inner));
        Rig { dir, api, piper, ctx }
    }

    /// Simulated host oneshot: once the reclaim sentinel appears, write the
    /// restart-completion stamp next to it (polled against a deadline).
    fn spawn_host_restart_sim(sentinel: std::path::PathBuf) {
        let stamp = sentinel.parent().unwrap().join("librespot-restart.stamp");
        tokio::spawn(async move {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if sentinel.exists() {
                    // Stamp mtime must strictly postdate the signal.
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    std::fs::write(&stamp, "1\n").unwrap();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
    }

    async fn mount_devices(api: &MockServer, present: bool) {
        let body = if present {
            json!({"devices": [
                {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
            ]})
        } else {
            json!({"devices": []})
        };
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(api)
            .await;
    }

    async fn spoken_texts(piper: &MockServer) -> Vec<String> {
        piper
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path() == "/speak")
            .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
            .filter_map(|b| b["text"].as_str().map(str::to_string))
            .collect()
    }

    /// "take back the kitchen speaker" → reclaim signalled → stamp + Radiobox
    /// listed → success outcome carrying the spoken confirmation.
    // spec: spotify-speaker-reclaim/voice-command-reclaims-and-confirms
    #[tokio::test]
    async fn take_back_kitchen_speaker_reclaims_and_confirms() {
        let rig = rig().await;
        mount_devices(&rig.api, true).await;
        let sentinel = rig.dir.path().join("reclaim/reclaim.request");
        spawn_host_restart_sim(sentinel.clone());

        let skill = ReclaimSpeakerSkill::new();
        let utt = Utterance::text("take back the kitchen speaker");
        let claim = skill.claim(&rig.ctx, &utt).await.expect("skill must claim");
        let outcome = skill
            .dispatch(&rig.ctx, &utt, claim)
            .await
            .expect("reclaim must succeed once Radiobox reappears");

        assert!(sentinel.exists(), "dispatch must signal the reclaim trigger");
        assert_eq!(
            outcome.confirmation.as_ref().map(|c| c.text.as_str()),
            Some("OK — the kitchen speaker is back."),
        );
        assert_eq!(outcome.result["state"], "reclaimed");
        assert_eq!(outcome.result["device_id"], "kitchen-id");
        assert!(
            !spoken_texts(&rig.piper)
                .await
                .iter()
                .any(|t| t.contains("isn't online")),
            "no offline error on success"
        );
    }

    /// "reclaim the kitchen speaker" with Radiobox never returning within the
    /// timeout → the offline error text is spoken via Piper.
    // spec: spotify-speaker-reclaim/voice-command-surfaces-failure
    #[tokio::test]
    async fn reclaim_kitchen_speaker_timeout_speaks_offline_error() {
        let rig = rig().await;
        mount_devices(&rig.api, false).await;
        let sentinel = rig.dir.path().join("reclaim/reclaim.request");
        spawn_host_restart_sim(sentinel.clone());

        let skill = ReclaimSpeakerSkill::new();
        let utt = Utterance::text("reclaim the kitchen speaker");
        let claim = skill.claim(&rig.ctx, &utt).await.expect("skill must claim");
        let failure = skill
            .dispatch(&rig.ctx, &utt, claim)
            .await
            .expect_err("reclaim must fail when Radiobox never returns");

        assert!(sentinel.exists(), "dispatch must signal the reclaim trigger");
        assert_eq!(failure.message, "reclaim_speaker_offline");
        assert_eq!(
            spoken_texts(&rig.piper).await,
            vec!["The kitchen speaker isn't online for Spotify.".to_string()],
        );
    }
}
