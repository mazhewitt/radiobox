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
use crate::resolve::{seek, SeekMode, SeekOutcome};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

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
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
    }
}

pub(super) async fn dispatch_back_to_live(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    // Spotify has its own live concept (none, really) — refuse here.
    if provider == Provider::Spotify {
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

    // Read resolver state to decide live vs on-demand vs idle. We do this
    // BEFORE firing TTS so we don't speak "returning to live" for nothing.
    let state = match crate::resolve::playback_state(&ctx.state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during back_to_live");
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "resolver_unavailable" }),
                "Sorry, I can't reach the player right now.",
            ));
        }
    };
    let resolver_state = state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(resolver_state, "idle" | "stopped") {
        return Ok(back_to_live_refusal(
            resolved,
            via,
            json!({ "action": "back_to_live", "status": "nothing_playing" }),
            "nothing's playing",
        ));
    }
    // Station ID presence is the live/on-demand discriminator (same gate as
    // restart). On-demand content has no station; back-to-live doesn't apply.
    let station_id = state.get("stationId").and_then(|v| v.as_str());
    if station_id.is_none() {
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

    // BBC live — POST {mode: "live_edge"} to the resolver. Speak "returning
    // to live" in parallel so the TTS covers the kill-and-respawn audible
    // gap when the resolver actually swaps from shim → master.
    let (seek_result, tts) = tokio::join!(
        seek(&ctx.state.config, 0, SeekMode::LiveEdge),
        dispatch_confirmation(&ctx.state, "returning to live"),
    );

    let outcome = match seek_result {
        Ok(o) => o,
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver live_edge seek failed");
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
            return Ok(envelope);
        }
    };

    let swapped = match outcome {
        SeekOutcome::Ok { swapped, .. } => swapped.unwrap_or(false),
        SeekOutcome::NoActiveLivePlayback | SeekOutcome::NoActivePlayback => {
            // Race: resolver reported playing on /state but live_edge says no
            // active live session (or the playing item changed mid-call).
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "nothing_playing" }),
                "nothing's playing",
            ));
        }
        SeekOutcome::OutOfBuffer { .. } => {
            // live_edge mode doesn't run the seek pre-check (no `position_s`
            // to check against `seekable-ranges`), so the resolver never
            // returns OutOfBuffer for this mode. Defensive arm in case the
            // resolver's contract drifts: surface as a refusal so we don't
            // mis-confirm a non-swap as success.
            return Ok(back_to_live_refusal(
                resolved,
                via,
                json!({ "action": "back_to_live", "status": "seek_failed" }),
                "Sorry, I couldn't get back to live.",
            ));
        }
    };

    // Successful swap or no-op — claim playing on the Bbc provider so a
    // subsequent pause/resume targets BBC, not Spotify.
    ctx.state
        .listen_window
        .note_provider_playing(Provider::Bbc)
        .await;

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
        via,
        tool: Some("playback_control".to_string()),
        result,
        // The "returning to live" TTS already fired in parallel above; do not
        // re-emit a confirmation here.
        confirmation: None,
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
    })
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
    use super::super::tests_common::{bbc_ctx_with_resolver, spotify_ctx};

    fn back_to_live_resolved() -> ResolvedCommand {
        ResolvedCommand {
            playable: ResolvedPlayable::Playback(PlaybackAction::BackToLive),
            heard_text: "back to live".to_string(),
        }
    }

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
}
