use radiobox_voice::skill::{IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::ResolvedCommand;
use serde_json::{json, Value};

use crate::confirmation::speak_error;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyError};

/// Provider- and content-kind-aware dispatch for `Restart`.
///
/// - **Spotify**: `SpotifyClient::restart_track()` (seek to position 0 of the
///   currently playing track). Silent on success. `NoActiveSession` → spoken
///   "nothing's playing on Spotify".
/// - **BBC idle/stopped**: spoken refusal "nothing's playing to restart".
/// - **BBC on-demand** (episode/podcast, identified by absent `stationId` on
///   resolver state): resolver `POST /seek` with `position_s: 0`. Silent on
///   success.
/// - **BBC live** (resolver state carries `stationId`): look up the BBC
///   schedule for the active station, identify the currently airing programme,
///   compute `delta_s` since `programme.start_time`, and `POST /seek` with
///   `position_s: delta_s, mode: "relative_back_from_live"`. Spoken
///   confirmation includes the programme title. `seek_out_of_buffer` and
///   schedule-fetch failures both surface as spoken refusals.
pub(super) async fn dispatch_restart(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    provider: Provider,
) -> Result<SkillOutcome, SkillFailure> {
    if provider == Provider::Spotify {
        return dispatch_restart_spotify(ctx, resolved, via).await;
    }
    dispatch_restart_bbc(ctx, resolved, via).await
}

async fn dispatch_restart_spotify(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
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
        return Err(failure.silent());
    }

    match ctx.state.spotify_client.restart_track().await {
        Ok(()) => {
            ctx.state
                .listen_window
                .note_provider_playing(Provider::Spotify)
                .await;
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({ "action": "restart", "provider": "spotify" }),
                // Silent — the track restarting from 0 IS the confirmation
                // (per design D3 in the playback-control-skip-volume change).
                confirmation: None,
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        }
        Err(SpotifyError::NoActiveSession) => {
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
        Err(err) => {
            tracing::warn!(
                target: "spotify",
                error = %err,
                "spotify restart failed",
            );
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_restart_failed: {err}"),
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
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        // Refusal envelope — /listening/start paused playback for the mic,
        // but we declined to act. Resume so the user doesn't sit in silence
        // after a "we heard you but can't" response.
        attributed_skill: Some("playback-control"),
    }
}

async fn dispatch_restart_bbc(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    // 1. Read resolver state to decide live vs on-demand vs idle.
    let state = match crate::resolve::playback_state(&ctx.state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during restart");
            return Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "resolver_unavailable" }),
                "Sorry, I can't reach the player right now.",
            ));
        }
    };
    let resolver_state = state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(resolver_state, "idle" | "stopped") {
        return Ok(restart_refusal_envelope(
            resolved,
            via,
            json!({ "action": "restart", "status": "nothing_playing" }),
            "nothing's playing to restart",
        ));
    }

    // 2. Station ID presence is the live/on-demand discriminator. Only the
    //    live-radio resolver path sets `stationId` on PlaybackState; on-demand
    //    content leaves it absent.
    let station_id = state
        .get("stationId")
        .and_then(|v| v.as_str())
        .map(String::from);

    if station_id.is_none() {
        // On-demand: seek to absolute 0.
        return dispatch_restart_bbc_on_demand(ctx, resolved, via).await;
    }
    dispatch_restart_bbc_live(ctx, resolved, via, station_id.unwrap()).await
}

async fn dispatch_restart_bbc_on_demand(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    use crate::resolve::{seek, SeekMode, SeekOutcome};
    match seek(&ctx.state.config, 0, SeekMode::Absolute).await {
        Ok(SeekOutcome::Ok { .. }) => {
            ctx.state
                .listen_window
                .note_provider_playing(Provider::Bbc)
                .await;
            Ok(SkillOutcome {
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
            })
        }
        Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
            Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "nothing_playing" }),
                "nothing's playing to restart",
            ))
        }
        Ok(SeekOutcome::OutOfBuffer { .. }) => {
            // Out-of-buffer doesn't apply to absolute on-demand seeks but the
            // resolver returns it for malformed paths; surface as a generic
            // refusal.
            Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "seek_failed", "provider": "bbc", "kind": "on_demand" }),
                "Sorry, I couldn't restart that.",
            ))
        }
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver seek failed during restart");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {err}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't restart that.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
    }
}

async fn dispatch_restart_bbc_live(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    station_id: String,
) -> Result<SkillOutcome, SkillFailure> {
    use crate::resolve::{schedule, seek, SeekMode, SeekOutcome};

    // Look up today's schedule (cache-first).
    let now = chrono::Utc::now();
    let today = now.date_naive();
    let cached = {
        let cache = ctx.state.schedule_cache.read().await;
        cache.get(&station_id, today)
    };
    let sched = match cached {
        Some(s) => s,
        None => match schedule(&ctx.state.config, &station_id, today).await {
            Ok(s) => {
                let mut cache = ctx.state.schedule_cache.write().await;
                cache.insert(station_id.clone(), today, s.clone());
                s
            }
            Err(err) => {
                tracing::warn!(target: "playback_control", station_id = %station_id, error = %err, "schedule fetch failed");
                return Ok(restart_refusal_envelope(
                    resolved,
                    via,
                    json!({
                        "action": "restart",
                        "status": "schedule_unavailable",
                        "provider": "bbc",
                        "kind": "live",
                    }),
                    "couldn't find the start of this programme",
                ));
            }
        },
    };

    // Identify the currently airing programme (start_time <= now < end_time).
    // If today's schedule has no matching programme, fall back to yesterday's
    // schedule — this handles BBC programmes that span midnight UTC (e.g. a
    // show that started at 23:30 UTC the previous day and ends at 00:30 UTC today).
    let current = sched
        .programmes
        .iter()
        .find(|p| p.start_time <= now && now < p.end_time);
    let programme = match current {
        Some(p) => p.clone(),
        None => {
            // Try yesterday's schedule before giving up.
            let yesterday = today.pred_opt().unwrap_or(today);
            let cached_yesterday = {
                let cache = ctx.state.schedule_cache.read().await;
                cache.get(&station_id, yesterday)
            };
            let yesterday_sched = match cached_yesterday {
                Some(s) => s,
                None => match schedule(&ctx.state.config, &station_id, yesterday).await {
                    Ok(s) => {
                        let mut cache = ctx.state.schedule_cache.write().await;
                        cache.insert(station_id.clone(), yesterday, s.clone());
                        s
                    }
                    Err(_) => {
                        // Yesterday's schedule also unavailable — give up.
                        return Ok(restart_refusal_envelope(
                            resolved,
                            via,
                            json!({
                                "action": "restart",
                                "status": "schedule_unavailable",
                                "provider": "bbc",
                                "kind": "live",
                            }),
                            "couldn't find the start of this programme",
                        ));
                    }
                },
            };
            match yesterday_sched
                .programmes
                .iter()
                .find(|p| p.start_time <= now && now < p.end_time)
            {
                Some(p) => p.clone(),
                None => {
                    return Ok(restart_refusal_envelope(
                        resolved,
                        via,
                        json!({
                            "action": "restart",
                            "status": "schedule_unavailable",
                            "provider": "bbc",
                            "kind": "live",
                        }),
                        "couldn't find the start of this programme",
                    ));
                }
            }
        }
    };
    let delta_s = (now - programme.start_time).num_seconds().max(0) as u32;
    let programme_title = programme.title.clone();

    match seek(&ctx.state.config, delta_s, SeekMode::RelativeBackFromLive).await {
        Ok(SeekOutcome::Ok { rewound_s, .. }) => {
            ctx.state
                .listen_window
                .note_provider_playing(Provider::Bbc)
                .await;
            let spoken = format!("going back to the start of {programme_title}");
            Ok(SkillOutcome {
                via,
                tool: Some("playback_control".to_string()),
                result: json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "live",
                    "rewound_s": rewound_s.unwrap_or(delta_s),
                    "programme_title": programme_title,
                }),
                confirmation: Some(radiobox_voice::skill::Confirmation::text(spoken)),
                activation_args: crate::skills::shared::activation_args_for(resolved),
                attributed_skill: Some("playback-control"),
            })
        }
        Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(restart_refusal_envelope(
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
        Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
            Ok(restart_refusal_envelope(
                resolved,
                via,
                json!({ "action": "restart", "status": "nothing_playing" }),
                "nothing's playing to restart",
            ))
        }
        Err(err) => {
            tracing::warn!(target: "playback_control", error = %err, "resolver seek failed during live restart");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {err}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't restart that.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }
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

    #[tokio::test]
    async fn bbc_restart_on_demand_seeks_to_zero() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
                "source": "tier3",
                // No stationId -> on-demand path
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

    #[tokio::test]
    async fn bbc_restart_live_seeks_back_to_programme_start() {
        // The currently-airing programme started 10 minutes ago.
        let now = chrono::Utc::now();
        let prog_start = now - chrono::Duration::minutes(10);
        let prog_end = prog_start + chrono::Duration::hours(1);

        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Radio 4",
                "source": "tier2",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;
        // Schedule lookup — orchestrator hits today's date.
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
        assert!(
            conf.text.contains("PM"),
            "spoken should mention programme: {}",
            conf.text
        );
    }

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

    /// Should-address 4: midnight UTC fallback for BBC live restart.
    ///
    /// When today's schedule has no programme matching "now", the orchestrator
    /// must fall back to yesterday's schedule and find a spanning programme there.
    /// This covers BBC programmes that start before midnight UTC and end after it.
    #[tokio::test]
    async fn bbc_restart_live_programme_spanning_midnight_found_in_yesterday_schedule() {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let prog_start = now - chrono::Duration::minutes(30);
        let prog_end = now + chrono::Duration::minutes(30);
        let yesterday = today.pred_opt().unwrap_or(today);

        let resolver = MockServer::start().await;

        // Resolver state: live radio.
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .mount(&resolver)
            .await;

        // Today's schedule: no programmes (empty list).
        let today_path = format!("/schedules/bbc_radio_fourfm/{}", today.format("%Y-%m-%d"));
        Mock::given(method("GET"))
            .and(path(&today_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [],
            })))
            .mount(&resolver)
            .await;

        // Yesterday's schedule: one programme spanning midnight UTC.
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

        // Seek succeeds.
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

        assert_eq!(outcome.result["action"], "restart");
        assert_eq!(outcome.result["provider"], "bbc");
        assert_eq!(outcome.result["kind"], "live");
        assert_eq!(outcome.result["programme_title"], "Late Night Jazz");
        let conf = outcome
            .confirmation
            .expect("live restart speaks programme title");
        assert!(
            conf.text.contains("Late Night Jazz"),
            "spoken should mention programme title: {}",
            conf.text
        );
    }

    /// Should-address 3: resolver_unavailable is distinct from nothing_playing.
    /// When the resolver /state endpoint is unreachable, the orchestrator must
    /// return status:"resolver_unavailable" (not "nothing_playing") so callers
    /// can distinguish a network fault from an idle player.
    #[tokio::test]
    async fn bbc_restart_resolver_unreachable_returns_resolver_unavailable() {
        // Point the context at a port that refuses connections.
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
}
