use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::ResolvedCommand;
use serde_json::{json, Value};

use crate::confirmation::speak_error;
use crate::playback_ops::{restart as ops_restart, PlaybackOpsError, RestartOutcome};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

use super::seek_resume::resume_after_seek;

/// Provider- and content-kind-aware dispatch for `Restart`.
///
/// Delegates all routing logic to `playback_ops::restart`. Maps
/// `RestartOutcome` / `PlaybackOpsError` into `SkillOutcome` / `SkillFailure`
/// with spoken phrases and side effects.
pub(super) async fn dispatch_restart(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    match ops_restart(&ctx.state).await {
        // ── Success outcomes ──────────────────────────────────────────────────
        Ok(RestartOutcome::SpotifyOk) => {
            resume_after_seek(ctx, Provider::Spotify).await;
            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result: json!({ "action": "restart", "provider": "spotify" }),
                // Silent — the track restarting from 0 IS the confirmation.
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }

        Ok(RestartOutcome::BbcOnDemandOk) => {
            resume_after_seek(ctx, Provider::Bbc).await;
            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "on_demand",
                }),
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }

        Ok(RestartOutcome::BbcLiveOk {
            rewound_s,
            programme_title,
            fell_short,
        }) => {
            resume_after_seek(ctx, Provider::Bbc).await;
            let spoken = if fell_short {
                format!(
                    "I can't go back to the start of {programme_title}, so I've gone back as far as I can"
                )
            } else {
                format!("going back to the start of {programme_title}")
            };
            Ok(SkillOutcome {
                reply_text: None,
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "live",
                    "rewound_s": rewound_s,
                    "programme_title": programme_title,
                }),
                confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
                follow_up: None,
            })
        }

        // ── Refusal outcomes ──────────────────────────────────────────────────
        Ok(RestartOutcome::NothingPlaying) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "nothing_playing" }),
            "nothing's playing to restart",
        )),

        Ok(RestartOutcome::ResolverUnavailable) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "resolver_unavailable" }),
            "Sorry, I can't reach the player right now.",
        )),

        Ok(RestartOutcome::ScheduleUnavailable) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({
                "action": "restart",
                "status": "schedule_unavailable",
                "provider": "bbc",
                "kind": "live",
            }),
            "couldn't find the start of this programme",
        )),

        Ok(RestartOutcome::RewindOutOfBuffer) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({
                "action": "restart",
                "status": "rewind_out_of_buffer",
                "provider": "bbc",
                "kind": "live",
            }),
            "can't rewind that far on live radio",
        )),

        Ok(RestartOutcome::OnDemandSeekFailed) => Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({
                "action": "restart",
                "status": "seek_failed",
                "provider": "bbc",
                "kind": "on_demand",
            }),
            "Sorry, I couldn't restart that.",
        )),

        // ── Error outcomes ────────────────────────────────────────────────────
        Err(PlaybackOpsError::SpotifyUnauthorised(reason)) => {
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_unauthorised: {reason}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::SpotifyNoActiveSession) => {
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session: no active playback session".to_string(),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "nothing's playing on Spotify").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::SpotifyRestartFailed(detail)) => {
            tracing::warn!(
                target: "spotify",
                error = %detail,
                "spotify restart failed",
            );
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_restart_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, Spotify isn't reachable right now.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::ResolverSeekFailed(detail)) => {
            tracing::warn!(target: "playback_control", error = %detail, "resolver seek failed during restart");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't restart that.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(
            err @ (PlaybackOpsError::SpotifyDeviceNotFound(_)
            | PlaybackOpsError::SpotifySkipFailed(_)
            | PlaybackOpsError::ResolverVolumeFailed(_)),
        ) => {
            unreachable!("restart cannot produce {err:?}")
        }
    }
}

/// Refusal helper: returns an `ok: true` envelope with a spoken phrase. Used
/// for the various "we heard you but can't do it" outcomes (idle, live rewind
/// out of buffer, schedule lookup failed).
fn restart_refusal_envelope(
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
        // Refusal envelope — /listening/start paused playback for the mic,
        // but we declined to act. Resume so the user doesn't sit in silence
        // after a "we heard you but can't" response.
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

#[cfg(test)]
mod tests {
    use radiobox_voice::skill::IntentVia;
    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::dispatch_playback;
    use super::super::tests_common::{bbc_ctx_with_resolver, restart_resolved, spotify_ctx};

    /// Spotify restart success: silent envelope with provider=spotify.
    // spec: skill-routing/play-again-routes-to-restart-not-to-a-content-provider-replay
    // spec: skill-routing/play-it-again-does-not-trigger-a-new-spotify-search
    // spec: playback/restart-while-current-provider-is-spotify-hits-spotify-web-api-seek
    #[tokio::test]
    async fn spotify_restart_success_returns_silent_envelope() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .and(query_param("position_ms", "0"))
            .and(query_param("device_id", "dev-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let ctx = spotify_ctx(&dir, &accounts, &api).await;
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("should succeed");

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["provider"], "spotify");
        assert!(
            outcome.confirmation.is_none(),
            "Spotify restart success must be silent (the track restarting is the confirmation)"
        );
    }

    /// Spotify NoActiveSession: SkillFailure with no_active_session in message.
    #[tokio::test]
    async fn spotify_restart_no_active_session_returns_spoken_error() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let ctx = spotify_ctx(&dir, &accounts, &api).await;
        let cmd = restart_resolved();
        let failure = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect_err("NoActiveSession should produce a failure");

        assert!(
            failure.message.contains("no_active_session")
                || failure.message.contains("NoActiveSession"),
            "failure message should identify the cause: {}",
            failure.message
        );
    }

    /// BBC idle: refusal envelope with status=nothing_playing and spoken phrase.
    #[tokio::test]
    async fn bbc_restart_on_idle_returns_refusal() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("idle should return ok envelope with refusal");

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["status"], "nothing_playing");
        let conf = outcome.confirmation.expect("refusal must speak");
        assert!(conf.text.contains("nothing"), "spoken: {}", conf.text);
    }

    /// BBC on-demand: silent success envelope with kind=on_demand.
    /// On-demand OutOfBuffer (defensive arm — resolver returns it for malformed
    /// absolute seeks) → `OnDemandSeekFailed` outcome → refusal envelope with
    /// `"seek_failed"` status and a spoken "Sorry, I couldn't restart that."
    #[tokio::test]
    async fn bbc_restart_on_demand_seek_failed_returns_refusal() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "buffered_s": 1800 }
            })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("on-demand seek_failed is a refusal envelope, not Err");

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["status"], "seek_failed");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["kind"], "on_demand");
        let conf = outcome.confirmation.expect("on-demand seek_failed speaks");
        assert!(
            conf.text.contains("couldn't restart"),
            "refusal should say couldn't restart: {}",
            conf.text
        );
    }

    #[tokio::test]
    async fn bbc_restart_on_demand_silent_success() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "position_s": 0,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("on-demand restart should succeed");

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["kind"], "on_demand");
        assert!(
            outcome.confirmation.is_none(),
            "on-demand restart success is silent"
        );
    }

    /// Programme started 7 h ago but the snapshot holds ~6 h: the resolver
    /// clamps to mpv's fractional snapshot duration, and the voice path says
    /// it has gone back as far as it can.
    // spec: playback/restart-on-bbc-live-when-the-programme-started-before-the-rewind-window
    // spec: live-radio/programme-restart-beyond-the-rewind-window
    #[tokio::test]
    async fn bbc_restart_live_beyond_rewind_window_says_as_far_as_it_can() {
        use crate::resolve::contracts::{contract, ContractExt};
        let now = chrono::Utc::now();
        let prog_start = now - chrono::Duration::hours(7);
        let prog_end = now + chrono::Duration::hours(1);

        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000abc",
                    "title": "PM",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }],
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                contract("seek/rewind-from-live").with_field("rewound_s", json!(21598.4)),
            ))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let outcome = dispatch_playback(&ctx, &restart_resolved(), IntentVia::Regex)
            .await
            .expect("clamped live restart is still a success");

        assert_eq!(outcome.result["kind"], "live");
        assert_eq!(outcome.result["rewound_s"], 21598u64);
        assert_eq!(outcome.result["programme_title"], "PM");
        let conf = outcome.confirmation.expect("spoken confirmation");
        assert_eq!(
            conf.text,
            "I can't go back to the start of PM, so I've gone back as far as I can"
        );
        assert!(!conf.text.contains("going back to the start of"));
    }

    /// BBC live success: spoken confirmation includes programme title.
    #[tokio::test]
    async fn bbc_restart_live_spoken_confirmation_includes_programme_title() {
        let now = chrono::Utc::now();
        let prog_start = now - chrono::Duration::minutes(10);
        let prog_end = prog_start + chrono::Duration::hours(1);

        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000abc",
                    "title": "PM",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }],
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 600,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("live restart should succeed");

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["kind"], "live");
        assert_eq!(outcome.result["programme_title"], "PM");
        let conf = outcome
            .confirmation
            .expect("live restart speaks programme title");
        assert_eq!(
            conf.text, "going back to the start of PM",
            "spoken must match exact template"
        );
    }

    /// BBC live out-of-buffer: refusal with status=rewind_out_of_buffer and spoken phrase.
    #[tokio::test]
    async fn bbc_restart_live_out_of_buffer_returns_refusal() {
        let now = chrono::Utc::now();
        let prog_start = now - chrono::Duration::hours(5);
        let prog_end = prog_start + chrono::Duration::hours(6);

        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000abc",
                    "title": "Long Strand",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }],
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 },
            })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("out-of-buffer should return refusal envelope");

        assert_eq!(outcome.result["status"], "rewind_out_of_buffer");
        let conf = outcome.confirmation.expect("refusal speaks");
        assert!(
            conf.text.contains("rewind"),
            "spoken should mention rewind limitation: {}",
            conf.text
        );
    }

    /// BBC live schedule unavailable: refusal with status=schedule_unavailable and spoken phrase.
    #[tokio::test]
    async fn bbc_restart_live_schedule_unavailable_returns_refusal() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(503).set_body_json(json!({
                "error": { "kind": "vpn_unavailable", "message": "..." }
            })))
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("schedule fail should return refusal envelope");

        assert_eq!(outcome.result["status"], "schedule_unavailable");
        let conf = outcome.confirmation.expect("refusal speaks");
        assert!(
            conf.text.contains("programme") || conf.text.contains("start"),
            "spoken should mention programme/start: {}",
            conf.text
        );
    }

    /// BBC resolver unreachable: status=resolver_unavailable (not nothing_playing).
    #[tokio::test]
    async fn bbc_restart_resolver_unreachable_returns_resolver_unavailable() {
        let ctx = bbc_ctx_with_resolver("http://127.0.0.1:1".to_string());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("resolver unreachable should return refusal envelope, not Err");

        assert_eq!(
            outcome.result["status"], "resolver_unavailable",
            "unreachable resolver must yield resolver_unavailable, got: {}",
            outcome.result
        );
        let conf = outcome
            .confirmation
            .expect("resolver unavailable must speak");
        assert!(
            conf.text.contains("reach") || conf.text.contains("player"),
            "spoken should mention reaching the player: {}",
            conf.text
        );
    }

    /// BBC live midnight UTC fallback: programme in yesterday's schedule found.
    #[tokio::test]
    async fn bbc_restart_live_programme_spanning_midnight_found_in_yesterday_schedule() {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let prog_start = now - chrono::Duration::minutes(30);
        let prog_end = now + chrono::Duration::minutes(30);
        let yesterday = today.pred_opt().unwrap_or(today);

        let resolver = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;

        let today_path = format!("/schedules/bbc_radio_fourfm/{}", today.format("%Y-%m-%d"));
        Mock::given(method("GET"))
            .and(path(&today_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [],
            })))
            .mount(&resolver)
            .await;

        let yesterday_path = format!(
            "/schedules/bbc_radio_fourfm/{}",
            yesterday.format("%Y-%m-%d")
        );
        Mock::given(method("GET"))
            .and(path(&yesterday_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000midnight",
                    "title": "Late Night Jazz",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }],
            })))
            .mount(&resolver)
            .await;

        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 1800,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let ctx = bbc_ctx_with_resolver(resolver.uri());
        let cmd = restart_resolved();
        let outcome = dispatch_playback(&ctx, &cmd, IntentVia::Regex)
            .await
            .expect("midnight fallback restart should succeed");

        assert_eq!(outcome.result["programme_title"], "Late Night Jazz");
        let conf = outcome
            .confirmation
            .expect("live restart speaks programme title");
        assert_eq!(
            conf.text, "going back to the start of Late Night Jazz",
            "spoken must match exact template"
        );
    }
}
