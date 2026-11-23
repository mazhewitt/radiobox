//! `audio-duck-on-wake`: a non-playback-control command spoken into a
//! wake duck resumes the ducked provider at end-of-listen.
//!
//! Each turn wakes (`/listening/start`, which ducks the playing provider
//! into `ListenDucked`), then posts `/listen` with a stub ASR transcript
//! for one command: NowPlaying, a weather query, a shopping-list add or a
//! volume change. End-of-listen must resume through the provider's own
//! API (the resolver's `/unpause` for BBC, never `/play`; the Spotify Web
//! API's bodyless `PUT /v1/me/player/play` for Spotify) and leave
//! `PlaybackIntent` at `Playing`. This is the orchestrator half: that the
//! resolver's `/unpause` resumes the same mpv from its paused position is
//! proven against the fake mpv in
//! `resolver/tests/unit/playback-behaviour/pause-keeps-podcast-position.test.ts`.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{body_string, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// --- rig ----------------------------------------------------------------

/// Resolver stub answering from the generated contracts and logging each
/// call as `"METHOD /path"`.
async fn spawn_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let router = Router::new().fallback(move |method: Method, uri: Uri| {
        let log = l.clone();
        async move {
            let path = uri.path().to_string();
            log.lock().unwrap().push(format!("{method} {path}"));
            let body = match path.as_str() {
                "/pause" => contract("state/paused"),
                "/unpause" => contract("unpause/playing"),
                "/state" => contract("state/playing-live"),
                _ => return (StatusCode::NOT_FOUND, Json(json!({}))).into_response(),
            };
            (StatusCode::OK, Json(body)).into_response()
        }
    });
    (spawn_server(router).await, log)
}

struct StubAsr(&'static str);

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.0.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr(transcript)))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

/// Spotify accounts + Web API mock: token refresh, pause and resume all
/// succeed; pause and resume are each expected exactly once.
async fn spawn_spotify() -> MockServer {
    let spotify = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&spotify)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&spotify)
        .await;
    // No body: a bare play resumes the current context where it paused.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(body_string(""))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&spotify)
        .await;
    spotify
}

fn write_dummy_token(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let p = dir.path().join("spotify-token.json");
    std::fs::write(
        &p,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    p
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse json")
}

async fn wake(app: &Router) -> u64 {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["result"]["listen_token"]
        .as_u64()
        .expect("listen_token")
}

async fn listen(app: &Router, token: u64) -> (StatusCode, Value) {
    let boundary = "radiobox-unpause-non-playback";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\nwakeword\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"listen_token\"\r\n\r\n{token}\r\n\
         --{boundary}--\r\n"
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listen")
                .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .expect("listen");
    let status = response.status();
    (status, body_json(response).await)
}

struct Turn {
    body: Value,
    resolver_calls: Vec<String>,
}

/// Duck `provider`'s playback with a wake, speak `transcript` into
/// `/listen`, and check end-of-listen left the intent at `Playing`.
/// `resolver` defaults to the contract stub; `tweak` sets per-command
/// config (weather / shopping backends).
async fn ducked_turn(
    provider: Provider,
    transcript: &'static str,
    resolver: Option<(TestServer, Arc<Mutex<Vec<String>>>)>,
    tweak: impl FnOnce(&mut radiobox_orchestrator::config::Config),
) -> Turn {
    // The volume rig's resolver has no `/pause`, so that turn opens the
    // window in-process (the same Playing -> ListenDucked transition).
    let http_wake = resolver.is_none();
    let (resolver, log) = match resolver {
        Some(r) => r,
        None => spawn_resolver().await,
    };
    let mut cfg = test_config();
    let token_dir = tempfile::TempDir::new().unwrap();
    let mut spotify = None;
    if provider == Provider::Spotify {
        let mock = spawn_spotify().await;
        cfg.subsystems.spotify_accounts_base = mock.uri();
        cfg.subsystems.spotify_api_base = mock.uri();
        spotify = Some(mock);
        cfg.spotify_token_path = write_dummy_token(&token_dir);
    }
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.asr_url = spawn_asr_stub(transcript).await;
    tweak(&mut cfg);
    let state = ServerState::new(cfg).expect("server state");
    let app = router(state.clone());

    state.playback.switch_provider(provider).await;
    state.conversation.note_provider_playing(provider).await;
    let token = if http_wake {
        wake(&app).await
    } else {
        state.conversation.start(&state).await
    };
    assert!(
        matches!(state.conversation.intent().await, PlaybackIntent::ListenDucked { .. }),
        "the wake ducked {provider:?} into ListenDucked"
    );
    let (status, body) = listen(&app, token).await;
    assert_eq!(status, StatusCode::OK, "{transcript}: {body}");
    assert_eq!(body["ok"], json!(true), "{transcript}: {body}");
    assert_eq!(state.conversation.current().await, None, "end-of-listen ran");
    assert_eq!(
        state.conversation.intent().await,
        PlaybackIntent::Playing,
        "{transcript}: end-of-listen transitions ListenDucked -> Playing"
    );
    let resolver_calls = log.lock().unwrap().clone();
    if let Some(spotify) = spotify {
        // Pause at wake and resume at end-of-listen both hit the Web API.
        spotify.verify().await;
    }
    Turn {
        body,
        resolver_calls,
    }
}

fn assert_bbc_resumed_in_place(transcript: &str, turn: &Turn) {
    let calls = &turn.resolver_calls;
    assert_eq!(
        calls.iter().filter(|c| *c == "POST /unpause").count(),
        1,
        "{transcript}: BBC resumed once via the resolver: {calls:?}"
    );
    assert!(
        !calls.iter().any(|c| c == "POST /play"),
        "{transcript}: resume continues the paused stream, no re-play: {calls:?}"
    );
}

// --- tests --------------------------------------------------------------

// spec: audio-duck-on-wake/unpause-after-non-playback-control-commands
#[tokio::test]
async fn non_playback_control_commands_resume_ducked_playback_and_return_to_playing() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let prev_now = std::env::var("RADIOBOX_WEATHER_NOW_HHMM").ok();
    // Weather is Gemma-routed; the regex-claimed commands never reach it.
    let ollama = spawn_ollama_returning_tool(
        "weather_query",
        json!({ "horizon": "today", "heard_text": "what's the weather today" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", "12:00");
    let open_meteo = spawn_open_meteo_stub().await;
    let (bridge, bridge_calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;

    // NowPlaying on BBC.
    let t = "what's playing";
    let turn = ducked_turn(Provider::Bbc, t, None, |_| {}).await;
    assert_eq!(turn.body["tool"], json!("now_playing"), "{}", turn.body);
    assert_bbc_resumed_in_place(t, &turn);

    // Weather on BBC.
    let t = "what's the weather today";
    let om = open_meteo.base_url.clone();
    let turn = ducked_turn(Provider::Bbc, t, None, move |c| {
        c.subsystems.open_meteo_base_url = om;
    })
    .await;
    assert_eq!(turn.body["tool"], json!("weather_query"), "{}", turn.body);
    assert_bbc_resumed_in_place(t, &turn);

    // Shopping-list add on BBC.
    let t = "add milk to the shopping list";
    let url = bridge.base_url.clone();
    let turn = ducked_turn(Provider::Bbc, t, None, move |c| {
        c.whatsapp_bridge_url = url;
        c.shopping_list_group_jid = "fam-jid@g.us".to_string();
    })
    .await;
    assert_eq!(turn.body["tool"], json!("add_to_shopping_list"), "{}", turn.body);
    assert_eq!(bridge_calls.lock().unwrap().len(), 1, "item sent to the bridge");
    assert_bbc_resumed_in_place(t, &turn);

    // Volume change on BBC (resolver stub that also serves /volume/host).
    let t = "louder";
    let turn = ducked_turn(
        Provider::Bbc,
        t,
        Some(spawn_volume_unpause_tracking_resolver().await),
        |_| {},
    )
    .await;
    assert_eq!(turn.body["tool"], json!("playback_control"), "{}", turn.body);
    assert_eq!(
        turn.resolver_calls,
        ["volume/host", "unpause"],
        "volume applied, then BBC resumed in place"
    );

    // Spotify owns playback: the resume goes through the Spotify Web API
    // (verified inside `ducked_turn`), never the resolver.
    let t = "add eggs to the shopping list";
    let url = bridge.base_url.clone();
    let turn = ducked_turn(Provider::Spotify, t, None, move |c| {
        c.whatsapp_bridge_url = url;
        c.shopping_list_group_jid = "fam-jid@g.us".to_string();
    })
    .await;
    assert_eq!(turn.body["tool"], json!("add_to_shopping_list"), "{}", turn.body);
    assert!(
        !turn
            .resolver_calls
            .iter()
            .any(|c| c == "POST /unpause" || c == "POST /play"),
        "a Spotify duck is not resumed via the resolver: {:?}",
        turn.resolver_calls
    );

    match prev_ollama {
        Some(v) => std::env::set_var("OLLAMA_BASE_URL", v),
        None => std::env::remove_var("OLLAMA_BASE_URL"),
    }
    match prev_now {
        Some(v) => std::env::set_var("RADIOBOX_WEATHER_NOW_HHMM", v),
        None => std::env::remove_var("RADIOBOX_WEATHER_NOW_HHMM"),
    }
}
