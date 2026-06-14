use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::http;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct TestServer {
    base_url: String,
    task: std::sync::Arc<tokio::task::JoinHandle<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn spawn_server(router: Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let addr = listener.local_addr().expect("listener addr");
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve router");
    });

    TestServer {
        base_url: format!("http://{}", addr),
        task: std::sync::Arc::new(task),
    }
}

async fn spawn_orchestrator(resolver_url: String) -> TestServer {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url,
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-test-activations-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-test-preferences-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    spawn_server(router).await
}

/// Like `spawn_orchestrator` but also returns the `ServerState` so
/// tests can mutate runtime state (e.g. flip `current_provider`)
/// before issuing HTTP calls.
async fn spawn_orchestrator_with_state(resolver_url: String) -> (TestServer, Arc<ServerState>) {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url,
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:8091".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::path::PathBuf::from("/tmp/radiobox-test-timer.json"),
        satellite_url: "http://127.0.0.1:8081".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-test-activations-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-test-preferences-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: radiobox_orchestrator::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/test-spotify-token.json"),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
    };
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state.clone());
    let server = spawn_server(router).await;
    (server, state)
}

async fn json_post(base_url: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{}", base_url, path))
        .json(&body)
        .send()
        .await
        .expect("POST response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("POST json body");
    (status, body)
}

async fn empty_post(base_url: &str, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{}", base_url, path))
        .send()
        .await
        .expect("POST response");
    let status = response.status();
    let body = response.json::<Value>().await.expect("POST json body");
    (status, body)
}

#[derive(Clone)]
struct ResolverState {
    requests: Arc<Mutex<Vec<Value>>>,
    next_response: Arc<Mutex<Value>>,
    next_status: Arc<Mutex<StatusCode>>,
}

async fn spawn_tracking_resolver() -> (TestServer, ResolverState) {
    let state = ResolverState {
        requests: Arc::new(Mutex::new(Vec::new())),
        // Default response is a playback envelope (for /play endpoint)
        next_response: Arc::new(Mutex::new(json!({
            "state": "playing",
            "title": "Dummy",
            "tier": "tier2",
            "source": "https://example.invalid/stream.m3u8"
        }))),
        next_status: Arc::new(Mutex::new(StatusCode::OK)),
    };

    let router_state = state.clone();

    let router = Router::new()
        .route(
            "/stream.m3u8",
            get(|| async { (StatusCode::OK, "#EXTM3U\n") }),
        )
        .route(
            "/health",
            get(|| async { (StatusCode::OK, Json(json!({}))) }),
        )
        .route(
            "/resolve",
            post({
                let st = router_state.clone();
                move |Json(body): Json<Value>| async move {
                    st.requests.lock().unwrap().push(body);
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/resolve",
            get({
                let st = router_state.clone();
                move |axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    st.requests
                        .lock()
                        .unwrap()
                        .push(json!({"query": params.get("q").cloned().unwrap_or_default()}));
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/search",
            post({
                let st = router_state.clone();
                move |Json(body): Json<Value>| async move {
                    st.requests.lock().unwrap().push(body);
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/play",
            post({
                let st = router_state.clone();
                move |Json(body): Json<Value>| async move {
                    st.requests.lock().unwrap().push(body);
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/pause",
            post({
                let st = router_state.clone();
                move || async move {
                    st.requests.lock().unwrap().push(json!({}));
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/stop",
            post({
                let st = router_state.clone();
                move || async move {
                    st.requests.lock().unwrap().push(json!({"stopped": true}));
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        )
        .route(
            "/state",
            get({
                let st = router_state.clone();
                move || async move {
                    let status = *st.next_status.lock().unwrap();
                    let resp = st.next_response.lock().unwrap().clone();
                    (status, Json(resp))
                }
            }),
        );

    let server = spawn_server(router).await;
    (server, state)
}

#[tokio::test]
async fn tracking_mcp_tools_to_resolver() {
    let (resolver, state) = spawn_tracking_resolver().await;
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    // Set response BEFORE making the first request
    *state.next_response.lock().unwrap() = json!({
        "state": "playing",
        "title": "Radio 4",
        "tier": "tier2",
        "source": format!("{}/stream.m3u8", resolver.base_url)
    });

    // test play_live_radio
    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);

    let req = { state.requests.lock().unwrap().pop().unwrap() };
    assert_eq!(req["kind"], "live_radio");
    assert_eq!(req["name"], "Radio 4");

    // test play_audio (curated brand — resolves via single kind:"audio" POST)
    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({"name": "In Our Time", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);

    let req = { state.requests.lock().unwrap().pop().unwrap() };
    assert_eq!(req["kind"], "audio");
    assert_eq!(req["name"], "In Our Time");

    // test search_bbc_sounds - search uses GET /resolve?q=...
    *state.next_response.lock().unwrap() = json!({"snapshot": "1. Test"});
    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/search_bbc_sounds",
        json!({"query": "news", "heard_text": "search"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);

    // Search hits GET /resolve?q=... endpoint
    let req = { state.requests.lock().unwrap().pop().unwrap() };
    assert_eq!(req["query"], "news");

    // test playback_control pause - hits /pause POST endpoint
    *state.next_response.lock().unwrap() = json!({"state": "paused"});
    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({"action": "pause", "heard_text": "pause"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);

    // Playback control pause hits /pause endpoint
    let req = { state.requests.lock().unwrap().pop().unwrap() };
    assert_eq!(req, json!({}));

    // test playback_control stop - hits /stop POST endpoint
    *state.next_response.lock().unwrap() = json!({"state": "stopped"});
    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/playback_control",
        json!({"action": "stop", "heard_text": "stop the radio"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);

    // Playback control stop hits /stop endpoint
    let req = { state.requests.lock().unwrap().pop().unwrap() };
    assert_eq!(req, json!({"stopped": true}));

    // Verify no lingering requests
    assert!(
        state.requests.lock().unwrap().is_empty(),
        "unexpected requests left on resolver mock: {:?}",
        state.requests.lock().unwrap()
    );
}

#[tokio::test]
async fn inbound_resolve_error_mapping() {
    let (resolver, state) = spawn_tracking_resolver().await;
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    // 1. unknown_entity (404)
    *state.next_status.lock().unwrap() = StatusCode::NOT_FOUND;
    *state.next_response.lock().unwrap() = json!({
        "error": { "kind": "unknown_entity", "message": "Not found" }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Nowhere", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(resp["error"]["kind"], "unknown_entity");

    // 2. tier_exhausted (422) -> maps to resolve_failed 502 in orchestrator
    *state.next_status.lock().unwrap() = StatusCode::UNPROCESSABLE_ENTITY;
    *state.next_response.lock().unwrap() = json!({
        "error": {
            "kind": "tier_exhausted",
            "message": "All tiers failed",
            "tried": [
                { "tier": "tier1", "reason": "failed" },
                { "tier": "tier2", "reason": "failed" }
            ]
        }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(resp["error"]["kind"], "resolve_failed");

    // 3. vpn_unavailable (503) -> maps to resolver_unreachable 503
    *state.next_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    *state.next_response.lock().unwrap() = json!({
        "error": { "kind": "vpn_unavailable", "message": "VPN down" }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp["error"]["kind"], "resolver_unreachable");

    // 4. browser_unavailable (503) -> maps to resolver_unreachable 503
    *state.next_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    *state.next_response.lock().unwrap() = json!({
        "error": { "kind": "browser_unavailable", "message": "Browser down" }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp["error"]["kind"], "resolver_unreachable");

    // 5. upstream_bad (502) -> maps to resolve_failed 502
    *state.next_status.lock().unwrap() = StatusCode::BAD_GATEWAY;
    *state.next_response.lock().unwrap() = json!({
        "error": { "kind": "upstream_bad", "message": "BBC returned 500" }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(resp["error"]["kind"], "resolve_failed");

    // 6. validation (400) -> maps to validation 400
    *state.next_status.lock().unwrap() = StatusCode::BAD_REQUEST;
    *state.next_response.lock().unwrap() = json!({
        "error": { "kind": "validation", "message": "Bad request" }
    });

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(resp["error"]["kind"], "validation");
}

#[tokio::test]
async fn connection_level_resolver_unreachable() {
    let orchestrator = spawn_orchestrator("http://127.0.0.1:1".to_string()).await; // Unreachable port

    let (status, resp) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_live_radio",
        json!({"station": "Radio 4", "heard_text": "play"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp["error"]["kind"], "resolver_unreachable");
}

// ── /listening/start tests ─────────────────────────────────────────────────

#[tokio::test]
async fn listening_start_pauses_via_resolver() {
    let (resolver, state) = spawn_tracking_resolver().await;
    // Set pause response to indicate something was playing
    *state.next_response.lock().unwrap() = json!({
        "state": "paused",
        "title": "Radio 4"
    });
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    let (status, resp) = empty_post(&orchestrator.base_url, "/listening/start").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["result"]["paused"], true);
    assert_eq!(resp["result"]["state"], "paused");

    // Verify resolver recorded a POST /pause
    let requests = state.requests.lock().unwrap();
    assert!(
        requests.iter().any(|r| r == &json!({})),
        "expected a POST /pause recorded: {:?}",
        *requests
    );
}

#[tokio::test]
async fn listening_start_returns_paused_false_when_idle() {
    let (resolver, state) = spawn_tracking_resolver().await;
    // Set pause response to indicate nothing was playing
    *state.next_response.lock().unwrap() = json!({
        "state": "idle"
    });
    let orchestrator = spawn_orchestrator(resolver.base_url.clone()).await;

    let (status, resp) = empty_post(&orchestrator.base_url, "/listening/start").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["result"]["paused"], false);
    assert_eq!(resp["result"]["state"], "idle");
}

#[tokio::test]
async fn listening_start_pauses_spotify_not_resolver_when_provider_is_spotify() {
    // When Spotify owns playback, /listening/start must NOT pause the
    // resolver (mpv only sees BBC). It must call SpotifyClient::pause.
    // The token file at /tmp/test-spotify-token.json doesn't exist, so
    // the client is degraded and the pause call returns Err — that's
    // fine: the handler logs and returns paused=false rather than
    // failing the wake.
    use radiobox_orchestrator::spotify::Provider;
    let (resolver, resolver_state) = spawn_tracking_resolver().await;
    let (orchestrator, server_state) =
        spawn_orchestrator_with_state(resolver.base_url.clone()).await;

    *server_state.current_provider.write().await = Provider::Spotify;

    let (status, resp) = empty_post(&orchestrator.base_url, "/listening/start").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["result"]["source"], "spotify");

    // Resolver MUST NOT have received a /pause — the BBC path is
    // skipped entirely when current_provider == Spotify.
    let requests = resolver_state.requests.lock().unwrap();
    assert!(
        requests.is_empty(),
        "resolver should receive no requests on Spotify-owned wake, got: {:?}",
        *requests
    );
}

#[tokio::test]
async fn listening_start_propagates_resolver_unreachable() {
    let orchestrator = spawn_orchestrator("http://127.0.0.1:1".to_string()).await;

    let (status, resp) = empty_post(&orchestrator.base_url, "/listening/start").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"]["kind"], "resolver_unreachable");
}
