//! Voice-channel `weather_fetching` interstitial: it is dispatched before
//! the open-meteo request, its failure never blocks the forecast, and a
//! WhatsApp turn never fires it. The satellite, open-meteo, Gemma and
//! Piper are all HTTP stubs; satellite and open-meteo calls go into one
//! shared, ordered event log.

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_voice::skill::IntentVia;
use radiobox_voice::VoiceConfig;
use serde_json::json;
use std::sync::{Arc, Mutex};

use super::channel_fixtures::{test_config, weather_today_command};
use super::channel_mocks::{canned_today_body, spawn, spawn_piper};
use super::dispatch::dispatch_weather;
use crate::server::ServerState;
use crate::skills::{Channel, OrchestratorContext, SkillOutcome, WaReplyTarget};

type Events = Arc<Mutex<Vec<String>>>;

/// Satellite whose `/play-canned/:id` answers `status` with the real
/// satellite's 404 body shape, logging `play-canned:<id>` into `events`.
async fn spawn_satellite(status: StatusCode, events: Events) -> String {
    let router = Router::new()
        .route(
            "/play-canned/:id",
            post(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let events = events.clone();
                    async move {
                        events.lock().unwrap().push(format!("play-canned:{id}"));
                        (status, Json(json!({"error": "unknown_canned_id", "id": id})))
                    }
                },
            ),
        )
        .route("/cancel-ack", post(|| async { StatusCode::ACCEPTED }));
    spawn(router).await
}

/// A base URL nothing listens on: connection refused at once.
async fn unreachable_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{addr}")
}

/// open-meteo stub that logs `open-meteo` into `events` per request.
async fn spawn_open_meteo_logging(events: Events) -> String {
    let body = Arc::new(canned_today_body());
    let router = Router::new().route(
        "/v1/forecast",
        get(move || {
            let body = body.clone();
            let events = events.clone();
            async move {
                events.lock().unwrap().push("open-meteo".to_string());
                Json((*body).clone())
            }
        }),
    );
    spawn(router).await
}

/// Gemma stub that fails at once, so the prose is the deterministic template.
async fn spawn_ollama_failing() -> String {
    let router = Router::new().route(
        "/api/chat",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    );
    spawn(router).await
}

/// Builds state against the given satellite and open-meteo, with TTS on a
/// recording Piper stub; returns the state and Piper's spoken texts.
async fn build(sat_url: String, om_url: String) -> (Arc<ServerState>, Events) {
    let (piper_url, spoken) = spawn_piper().await;
    let mut cfg = test_config(sat_url);
    cfg.subsystems.open_meteo_base_url = om_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let mut state = ServerState::new(cfg).unwrap();
    Arc::get_mut(&mut state)
        .expect("fresh ServerState has a single owner")
        .voice_config = Arc::new(VoiceConfig {
        ollama_base_url: spawn_ollama_failing().await,
        ..VoiceConfig::default()
    });
    (state, spoken)
}

async fn run(ctx: &OrchestratorContext) -> SkillOutcome {
    dispatch_weather(ctx, &weather_today_command(), IntentVia::Llm)
        .await
        .expect("dispatch_weather must succeed")
}

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Voice turn: `/play-canned/weather_fetching` reaches the satellite
/// before the first open-meteo request, and the fetch still happens
/// (state "ok") whatever the interstitial's outcome: 202, 404, 503 or an
/// unreachable satellite.
// spec: weather-forecast/voice-turn-fires-the-interstitial-before-fetch
#[tokio::test]
async fn voice_turn_posts_interstitial_before_open_meteo_whatever_its_outcome() {
    for case in ["202", "404", "503", "unreachable"] {
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let sat_url = match case {
            "202" => spawn_satellite(StatusCode::ACCEPTED, events.clone()).await,
            "404" => spawn_satellite(StatusCode::NOT_FOUND, events.clone()).await,
            "503" => spawn_satellite(StatusCode::SERVICE_UNAVAILABLE, events.clone()).await,
            _ => unreachable_url().await,
        };
        let om_url = spawn_open_meteo_logging(events.clone()).await;
        let (state, _spoken) = build(sat_url, om_url).await;
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);

        let outcome = run(&ctx).await;

        let log = events.lock().unwrap().clone();
        let first_fetch = log
            .iter()
            .position(|e| e == "open-meteo")
            .unwrap_or_else(|| panic!("{case}: open-meteo must be fetched; events {log:?}"));
        if case != "unreachable" {
            let interstitial = log
                .iter()
                .position(|e| e == "play-canned:weather_fetching")
                .unwrap_or_else(|| panic!("{case}: interstitial must be posted; events {log:?}"));
            assert!(
                interstitial < first_fetch,
                "{case}: interstitial must precede the open-meteo request; events {log:?}"
            );
        }
        assert_eq!(outcome.result["state"], "ok", "{case}: forecast must be served");
    }
}

/// Satellite 404 on the interstitial: a WARN names the id, open-meteo is
/// still fetched, and the forecast prose is still spoken through
/// `dispatch_confirmation` (Piper `/speak`).
// spec: weather-forecast/satellite-404-on-the-interstitial-does-not-block-the-forecast
#[tokio::test]
async fn satellite_404_on_interstitial_warns_with_id_and_still_speaks_forecast() {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sat_url = spawn_satellite(StatusCode::NOT_FOUND, events.clone()).await;
    let om_url = spawn_open_meteo_logging(events.clone()).await;
    let (state, spoken) = build(sat_url, om_url).await;
    let ctx = OrchestratorContext::with_channel(state, Channel::Voice);

    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Capture(buf.clone()))
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let outcome = run(&ctx).await;
    drop(guard);
    let logs = String::from_utf8(buf.lock().unwrap().clone()).unwrap();

    let warn_line = logs
        .lines()
        .find(|l| l.contains("WARN") && l.contains("interstitial"))
        .unwrap_or_else(|| panic!("a WARN for the interstitial failure; logs:\n{logs}"));
    assert!(
        warn_line.contains("weather_fetching"),
        "the WARN must name the id; got: {warn_line}"
    );

    let log = events.lock().unwrap().clone();
    assert_eq!(log[0], "play-canned:weather_fetching");
    assert!(log.iter().any(|e| e == "open-meteo"), "fetch still runs; events {log:?}");

    assert_eq!(outcome.result["state"], "ok");
    let prose = outcome.result["spoken"].as_str().expect("result.spoken");
    assert_eq!(
        spoken.lock().unwrap().clone(),
        vec![prose.to_string()],
        "the forecast prose must still be spoken via dispatch_confirmation"
    );
}

/// WhatsApp inbound turn: no `/play-canned` call at all (and no Piper
/// audio), the reply target is untouched, and the prose rides in
/// `reply_text` — what the WhatsApp fan-out sends to `wa_reply_to`.
// spec: weather-forecast/whatsapp-inbound-does-not-fire-the-interstitial
#[tokio::test]
async fn whatsapp_turn_fires_no_interstitial_and_keeps_reply_fan_out() {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sat_url = spawn_satellite(StatusCode::ACCEPTED, events.clone()).await;
    let om_url = spawn_open_meteo_logging(events.clone()).await;
    let (state, spoken) = build(sat_url, om_url).await;
    let target = WaReplyTarget {
        chat_jid: "123@s.whatsapp.net".to_string(),
        message_id: "MSG1".to_string(),
    };
    let ctx = OrchestratorContext::with_wa_reply_to(state, target);
    assert_eq!(ctx.channel, Channel::Whatsapp);

    let outcome = run(&ctx).await;

    let log = events.lock().unwrap().clone();
    assert!(
        !log.iter().any(|e| e.starts_with("play-canned:")),
        "WhatsApp turn must not call play_canned; events {log:?}"
    );
    assert!(log.iter().any(|e| e == "open-meteo"));
    assert!(spoken.lock().unwrap().is_empty(), "no satellite audio");

    let reply = ctx.wa_reply_to.as_ref().expect("reply target kept");
    assert_eq!(reply.chat_jid, "123@s.whatsapp.net");
    assert_eq!(reply.message_id, "MSG1");
    assert_eq!(outcome.result["state"], "ok");
    assert!(outcome.confirmation.is_none());
    let prose = outcome.result["spoken"].as_str().expect("result.spoken");
    assert_eq!(outcome.reply_text.as_deref(), Some(prose));
}
