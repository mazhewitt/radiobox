//! BackToLive dispatch — return to the live edge of current live-radio
//! playback (per the live-radio-rewind-via-manifest-shim change). The
//! resolver swaps mpv from the manifest-shim URL to BBC's master live URL
//! when the user is rewound; on the master URL already the swap is a no-op.
//!
//! Audible-gap mitigation: we fire the "returning to live" Piper TTS in
//! parallel with the resolver POST so the speech plays during the mpv
//! kill-and-respawn window. When the resolver responds with `swapped: false`
//! (no respawn happened), the TTS still plays — by then it has already
//! started, and the user gets a brief acknowledgement of the request.

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use radiobox_voice::ResolvedCommand;
use serde_json::{json, Value};

use crate::confirmation::dispatch_confirmation;
use crate::playback_ops::{
    back_to_live_precheck, back_to_live_seek, BackToLivePrecheck, BackToLiveSeekOutcome,
    PlaybackOpsError,
};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

use super::seek_resume::resume_after_seek;

/// Refusal helper — returns an `ok: true` envelope with a spoken phrase.
/// Used for the "we heard you but can't do it" outcomes (nothing playing,
/// on-demand episode, Spotify provider, resolver unreachable).
fn back_to_live_refusal(
    resolved: &ResolvedCommand,
    via: IntentVia,
    result: Value,
    spoken: &str,
) -> SkillOutcome {
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

pub(super) async fn dispatch_back_to_live(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    match back_to_live_precheck(&ctx.state).await {
        BackToLivePrecheck::NotApplicableSpotify => {
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({
                    "action": "back_to_live",
                    "status": "not_applicable",
                    "provider": "spotify",
                }),
                "nothing to catch up to",
            ));
        }
        BackToLivePrecheck::ResolverUnavailable => {
            tracing::warn!(target: "playback_control", "resolver state fetch failed during back_to_live");
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "resolver_unavailable" }),
                "Sorry, I can't reach the player right now.",
            ));
        }
        BackToLivePrecheck::NothingPlaying => {
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "nothing_playing" }),
                "nothing's playing",
            ));
        }
        BackToLivePrecheck::OnDemandNoOp => {
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({
                    "action": "back_to_live",
                    "status": "not_applicable",
                    "provider": "bbc",
                    "kind": "on_demand",
                }),
                "nothing to catch up to",
            ));
        }
        BackToLivePrecheck::LiveReady => {
            // Continue to parallel seek + TTS below.
        }
    }

    // BBC live — POST {mode: "live_edge"} to the resolver. Speak "returning
    // to live" in parallel so the TTS covers the kill-and-respawn audible
    // gap when the resolver actually swaps from shim → master.
    let (seek_result, tts) = tokio::join!(
        back_to_live_seek(&ctx.state),
        dispatch_confirmation(&ctx.state, "returning to live"),
    );

    match seek_result {
        Ok(BackToLiveSeekOutcome::Ok { swapped }) => {
            // Successful swap or no-op — claim playing on the Bbc provider so a
            // subsequent pause/resume targets BBC, not Spotify, and resume: a
            // swap keeps a paused session paused (row H).
            resume_after_seek(ctx, Provider::Bbc).await;

            let mut result = json!({
                "heard_text": resolved.heard_text,
                "action": "back_to_live",
                "provider": "bbc",
                "kind": "live",
                "swapped": swapped,
            });
            if let Some(tts) = tts {
                let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
                result["tts"] = diag;
            }

            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result,
                // The "returning to live" TTS already fired in parallel above; do not
                // re-emit a confirmation here.
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }
        Ok(BackToLiveSeekOutcome::NothingPlaying) => {
            // Race: resolver reported playing on /state but live_edge says no
            // active live session. The parallel TTS already fired and will say
            // "returning to live"; the deferred refusal here then says "nothing's
            // playing". That's a double-audio UX wrinkle, but it matches the
            // pre-refactor monolithic flow — fixing it is a behavior change and
            // is out of scope for this refactor (proposal: "no voice outcome
            // changes"). See critic review on extract-playback-ops.
            Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "nothing_playing" }),
                "nothing's playing",
            ))
        }
        Ok(BackToLiveSeekOutcome::SeekFailed) => {
            // live_edge mode doesn't run the seek pre-check, so the resolver
            // never returns OutOfBuffer for this mode. Defensive arm.
            Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "seek_failed" }),
                "Sorry, I couldn't get back to live.",
            ))
        }
        Err(PlaybackOpsError::ResolverSeekFailed(_)) => {
            tracing::warn!(target: "playback_control", "resolver live_edge seek failed");
            let mut envelope = back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "resolver_unavailable" }),
                "Sorry, I can't reach the player right now.",
            );
            // The parallel TTS already fired; suppress the duplicate refusal speech.
            if let Some(tts) = tts {
                if let Ok(value) = serde_json::to_value(tts) {
                    envelope.result["tts"] = value;
                    envelope.confirmation = None;
                }
            }
            Ok(envelope)
        }
        Err(
            PlaybackOpsError::SpotifyUnauthorised(_)
            | PlaybackOpsError::SpotifyNoActiveSession
            | PlaybackOpsError::SpotifyDeviceNotFound(_)
            | PlaybackOpsError::SpotifySkipFailed(_)
            | PlaybackOpsError::SpotifyRestartFailed(_)
            | PlaybackOpsError::ResolverVolumeFailed(_),
        ) => unreachable!(
            "back_to_live_seek only returns ResolverSeekFailed; \
             SpotifyUnauthorised, SpotifyNoActiveSession, SpotifyDeviceNotFound, \
             SpotifySkipFailed, SpotifyRestartFailed, ResolverVolumeFailed are \
             unreachable from this call site"
        ),
    }
}

#[cfg(test)]
mod tests {
    use radiobox_voice::skill::IntentVia;
    use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::dispatch_playback;
    use super::super::tests_common::{bbc_ctx_with_resolver, config_with_resolver, spotify_ctx};
    use crate::config::Config;
    use crate::server::ServerState;
    use crate::skills::OrchestratorContext;

    fn back_to_live_resolved() -> ResolvedCommand {
        ResolvedCommand {
            playable: ResolvedPlayable::Playback(PlaybackAction::BackToLive),
            heard_text: "back to live".to_string(),
        }
    }

    /// Build a context with TTS enabled, pointing at a mock TTS server and resolver.
    fn bbc_ctx_with_tts_and_resolver(
        resolver_url: String,
        tts_url: String,
        satellite_url: String,
    ) -> OrchestratorContext {
        let cfg = Config {
            dry_run: false,
            resolver_url,
            tts_url,
            tts_enabled: true,
            satellite_url,
            ..super::super::tests_common::test_config()
        };
        let state = ServerState::new(cfg).expect("state");
        OrchestratorContext::new(state)
    }

    // ── Existing routing tests (kept — verify adapter spoken phrases and envelope shapes) ──

    // spec: skill-routing/back-to-live-claims-to-playbackcontrolskill-with-playbackaction-backtolive
    #[tokio::test]
    async fn bbc_back_to_live_swaps_from_shim_to_master() {
        let resolver = MockServer::start().await;
        // State: live radio playing.
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        // Resolver swaps shim→master and reports swapped:true.
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": true,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC live back-to-live should succeed");

        assert_eq!(outcome.result["action"], "back_to_live");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["kind"], "live");
        assert_eq!(outcome.result["swapped"], true);
        // The "returning to live" TTS fires in parallel, not as a sequential
        // confirmation — the dispatched envelope has no confirmation slot
        // populated (confirmation: None).
        assert!(
            outcome.confirmation.is_none(),
            "back-to-live success uses parallel TTS, not a deferred confirmation"
        );
    }

    // spec: live-radio/back-to-live-when-already-on-the-master-live-url-is-a-no-op
    #[tokio::test]
    async fn bbc_back_to_live_already_on_master_is_no_op() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("no-op back-to-live should succeed");

        assert_eq!(outcome.result["swapped"], false);
    }

    #[tokio::test]
    async fn bbc_back_to_live_on_demand_returns_not_applicable() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
                // No stationId — on-demand.
            })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("on-demand back-to-live should return refusal envelope");

        assert_eq!(outcome.result["status"], "not_applicable");
        assert_eq!(outcome.result["kind"], "on_demand");
        let conf = outcome.confirmation.expect("refusal speaks");
        assert!(
            conf.text.contains("catch up") || conf.text.contains("nothing"),
            "refusal should hint at nothing-to-catch-up-to: {}",
            conf.text
        );
    }

    #[tokio::test]
    async fn bbc_back_to_live_when_idle_returns_nothing_playing() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("idle back-to-live should return refusal envelope");

        assert_eq!(outcome.result["status"], "nothing_playing");
    }

    #[tokio::test]
    async fn bbc_back_to_live_resolver_unreachable_returns_resolver_unavailable() {
        let ctx = bbc_ctx_with_resolver("http://127.0.0.1:1".to_string());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("unreachable resolver returns refusal envelope, not Err");

        assert_eq!(outcome.result["status"], "resolver_unavailable");
        let conf = outcome.confirmation.expect("resolver_unavailable speaks");
        assert!(
            conf.text.contains("reach") || conf.text.contains("player"),
            "refusal should mention reaching the player: {}",
            conf.text
        );
    }

    #[tokio::test]
    async fn spotify_back_to_live_returns_not_applicable() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        let ctx = spotify_ctx(&dir, &accounts, &api).await;
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("Spotify back-to-live should return refusal envelope");

        assert_eq!(outcome.result["status"], "not_applicable");
        assert_eq!(outcome.result["provider"], "spotify");
    }

    // ── Task 7.3: TTS-firing tests (result["tts"] approach) ──
    //
    // `dispatch_confirmation` only fires an HTTP call when `tts_enabled: true`.
    // When TTS fires and succeeds, the success path sets `result["tts"]` in the
    // SkillOutcome result. When TTS is disabled (tts_client is None), result["tts"]
    // is absent. We use a lightweight Piper stub (POST /speak → 200) to verify
    // TTS fired exactly once on the success path and zero times on early-exit paths.

    /// Voice success path: `BackToLiveSeekOutcome::Ok` → TTS fires exactly once.
    /// Verified via: result["tts"] is present (TTS fired and set the field).
    #[tokio::test]
    async fn voice_back_to_live_live_ready_fires_tts_exactly_once() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "mode": "live_edge",
                "swapped": true,
            })))
            .mount(&resolver)
            .await;

        // TTS stub: POST /speak → 200. We mount it as MockServer so we can
        // assert it was called exactly once via .expect(1).
        let tts_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "duration_ms": 500,
                "audio_out": "default",
                "voice": "en_GB-northern_english_male-medium",
                "chars": 16,
            })))
            .expect(1)
            .mount(&tts_server)
            .await;

        // Satellite: return 404 so canned short-circuit falls through to Piper.
        let satellite = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": "unknown_canned_id",
            })))
            .mount(&satellite)
            .await;

        let ctx = bbc_ctx_with_tts_and_resolver(resolver.uri(), tts_server.uri(), satellite.uri());
        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("live ready should succeed");

        assert_eq!(outcome.result["action"], "back_to_live");
        assert_eq!(outcome.result["swapped"], true);
        // result["tts"] is present only when TTS fired — confirms the parallel call happened.
        assert!(
            outcome.result.get("tts").is_some(),
            "result['tts'] must be present when TTS fired on success path"
        );
        // tts_server's .expect(1) mock verifies exactly one POST /speak call on drop.
    }

    /// Spotify early-exit path: `NotApplicableSpotify` → TTS does NOT fire.
    /// The early-exit refusal uses `Confirmation::text(...)` (deferred, no HTTP),
    /// so zero POST /speak calls occur.
    #[tokio::test]
    async fn voice_back_to_live_spotify_refusal_fires_tts_zero_times() {
        let tts_server = MockServer::start().await;
        // No mocks mounted — any POST /speak would cause wiremock to panic on
        // unexpected request, asserting zero calls naturally.
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "duration_ms": 500,
                "audio_out": "default",
                "voice": "en_GB-northern_english_male-medium",
                "chars": 16,
            })))
            .expect(0)
            .mount(&tts_server)
            .await;

        let satellite = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&satellite)
            .await;

        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        // Build a Spotify ctx with TTS enabled.
        use crate::spotify::{Provider, SpotifyClient};
        use std::sync::Arc;

        let token_path = dir.path().join("spotify-token.json");
        std::fs::write(
            &token_path,
            serde_json::to_string(&json!({
                "refresh_token": "RT",
                "client_id": "test_client_id",
                "obtained_at": 0u64,
                "scopes": "user-modify-playback-state",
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
            .mount(&accounts)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path_regex("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
            })))
            .mount(&api)
            .await;

        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
        );

        let cfg = Config {
            dry_run: false,
            tts_url: tts_server.uri(),
            tts_enabled: true,
            satellite_url: satellite.uri(),
            ..super::super::tests_common::test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.spotify_client = spotify_client;
        inner.playback.seed_provider_for_test(Provider::Spotify);
        let ctx = OrchestratorContext::new(Arc::new(inner));

        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("Spotify refusal is Ok");

        assert_eq!(outcome.result["status"], "not_applicable");
        assert_eq!(outcome.result["provider"], "spotify");
        // The early-exit refusal uses Confirmation::text (deferred), no HTTP TTS call.
        // result["tts"] is absent — no TTS diagnostic was captured.
        assert!(
            outcome.result.get("tts").is_none(),
            "result['tts'] must be absent on early-exit refusal (no TTS fired)"
        );
        // tts_server's .expect(0) mock verifies no POST /speak was called on drop.
    }

    /// BBC early-exit (idle) precheck refusal must also fire zero TTS calls.
    /// Mirrors `voice_back_to_live_spotify_refusal_fires_tts_zero_times` but
    /// for a BBC-side precheck refusal — proves the precheck short-circuit
    /// behaves identically across precheck variants, not just the Spotify one.
    #[tokio::test]
    async fn voice_back_to_live_bbc_idle_refusal_fires_tts_zero_times() {
        let tts_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/speak"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "duration_ms": 500,
                "audio_out": "default",
                "voice": "en_GB-northern_english_male-medium",
                "chars": 16,
            })))
            .expect(0)
            .mount(&tts_server)
            .await;

        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .mount(&resolver)
            .await;

        let satellite = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&satellite)
            .await;

        let cfg = Config {
            dry_run: false,
            tts_url: tts_server.uri(),
            tts_enabled: true,
            satellite_url: satellite.uri(),
            resolver_url: resolver.uri(),
            ..super::super::tests_common::test_config()
        };
        let base = ServerState::new(cfg).expect("state");
        let ctx = OrchestratorContext::new(base);

        let cmd = back_to_live_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("BBC idle refusal is Ok");

        assert_eq!(outcome.result["status"], "nothing_playing");
        assert!(
            outcome.result.get("tts").is_none(),
            "result['tts'] must be absent on early-exit refusal (no TTS fired)"
        );
        // tts_server's .expect(0) mock verifies no POST /speak was called on drop.
    }
}
