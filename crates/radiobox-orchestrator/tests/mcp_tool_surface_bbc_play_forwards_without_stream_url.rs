//! mcp-tool-surface: the BBC play tools (`play_live_radio`, `play_audio`)
//! forward to the resolver and answer with an envelope that carries no
//! stream URL, on the unranked `/play` path and on the ranked
//! `/resolve/candidates` + `/play/chosen` path (including a brand that is not
//! in the curated catalog).
//!
//! The resolver is a wiremock answering with the resolver's real contract
//! bodies; every request it receives is read back.

use axum::http::StatusCode;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_orchestrator(resolver_url: String, on_demand_ranking: bool) -> String {
    let mut cfg = Config {
        resolver_url,
        dry_run: false,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        ..Config::test_default()
    };
    cfg.subsystems.on_demand_ranking = on_demand_ranking;
    // No LLM is reachable: a ranked pick must come from the deterministic path.
    cfg.subsystems.ollama_base_url = "http://127.0.0.1:9".to_string();
    let state = ServerState::new(cfg).expect("server state");
    let router = http::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{}", addr)
}

async fn mount_idle_state(resolver: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(resolver)
        .await;
}

async fn post_tool(base: &str, tool: &str, body: Value) -> (StatusCode, Value) {
    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/{tool}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    (status, r.json::<Value>().await.unwrap())
}

async fn bodies_posted_to(resolver: &MockServer, route: &str) -> Vec<Value> {
    resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path() == route)
        .map(|r| serde_json::from_slice(&r.body).expect("json request body"))
        .collect()
}

/// Every key and string value at every nesting level, as `(key, value)`.
fn walk<'a>(v: &'a Value, key: &'a str, out: &mut Vec<(&'a str, &'a Value)>) {
    out.push((key, v));
    match v {
        Value::Object(map) => map.iter().for_each(|(k, c)| walk(c, k, out)),
        Value::Array(items) => items.iter().for_each(|c| walk(c, key, out)),
        _ => {}
    }
}

fn assert_no_stream_url(envelope: &Value) {
    let mut nodes = Vec::new();
    walk(envelope, "", &mut nodes);
    for (key, value) in nodes {
        let k = key.to_lowercase();
        assert!(
            !(k.contains("stream") || k.contains("url")),
            "envelope carries a stream-URL field `{key}`: {envelope}"
        );
        if let Some(s) = value.as_str() {
            let s = s.to_lowercase();
            assert!(
                !(s.contains("://") || s.contains(".m3u8") || s.contains(".mp3")),
                "envelope carries a URL value `{s}`: {envelope}"
            );
        }
    }
}

// spec: mcp-tool-surface/play-live-radio-forwards-to-resolver-play-and-returns-no-stream-url
#[tokio::test]
async fn play_live_radio_forwards_raw_station_name_to_play_and_echoes_it_without_stream_url() {
    let resolver = MockServer::start().await;
    mount_idle_state(&resolver).await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .mount(&resolver)
        .await;
    let base = spawn_orchestrator(resolver.uri(), false).await;

    let (status, envelope) = post_tool(
        &base,
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio four" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{envelope}");
    assert_eq!(
        bodies_posted_to(&resolver, "/play").await,
        vec![json!({ "kind": "live_radio", "name": "Radio 4" })]
    );
    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("play_live_radio"));
    assert_eq!(envelope["error"], Value::Null);
    let result = &envelope["result"];
    assert_eq!(result["station_id"], json!("Radio 4"));
    assert!(result.get("tier").is_some(), "tier key present: {result}");
    assert_eq!(result["source"], json!("tier2"));
    assert_eq!(result["state"], json!("playing"));
    assert_eq!(result["title"], json!("Radio 4"));
    assert_eq!(result["heard_text"], json!("play radio four"));
    assert_no_stream_url(&envelope);
}

// spec: mcp-tool-surface/play-audio-forwards-to-resolver-and-returns-no-stream-url
#[tokio::test]
async fn play_audio_unranked_forwards_audio_kind_to_play_and_returns_programme_without_stream_url() {
    let resolver = MockServer::start().await;
    mount_idle_state(&resolver).await;
    let played = contract("play/tier1");
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(played.clone()))
        .mount(&resolver)
        .await;
    let base = spawn_orchestrator(resolver.uri(), false).await;

    let (status, envelope) = post_tool(
        &base,
        "play_audio",
        json!({ "name": "in our time", "heard_text": "play in our time" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{envelope}");
    assert_eq!(
        bodies_posted_to(&resolver, "/play").await,
        vec![json!({ "kind": "audio", "name": "in our time" })]
    );
    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("play_audio"));
    assert_eq!(envelope["error"], Value::Null);
    let result = &envelope["result"];
    assert_eq!(result["programme"], json!("in our time"));
    assert!(result.get("tier").is_some(), "tier key present: {result}");
    assert_eq!(result["source"], json!("tier1"));
    assert_eq!(result["state"], json!("playing"));
    assert_eq!(result["title"], played["title"]);
    assert_no_stream_url(&envelope);
}

// spec: mcp-tool-surface/play-audio-forwards-to-resolver-and-returns-no-stream-url
#[tokio::test]
async fn play_audio_ranked_reports_the_played_pid_as_chosen_programme_id_without_stream_url() {
    let resolver = MockServer::start().await;
    mount_idle_state(&resolver).await;
    let basic = contract("resolve-candidates/basic");
    let only = basic["candidates"][0]
        .clone()
        .with_field("programme_id", json!("b006qykl"))
        .with_field("title", json!("In Our Time"))
        .with_field("href", json!("https://www.bbc.co.uk/programmes/b006qykl"))
        .with_field("score", json!(1.0));
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            basic
                .with_field("query", json!("in our time"))
                .with_field("candidates", json!([only])),
        ))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("programme_id", json!("b006qykl")),
        ))
        .mount(&resolver)
        .await;
    let base = spawn_orchestrator(resolver.uri(), true).await;

    let (status, envelope) = post_tool(
        &base,
        "play_audio",
        json!({ "name": "in our time", "heard_text": "play in our time" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{envelope}");
    let plays = bodies_posted_to(&resolver, "/play/chosen").await;
    assert_eq!(plays.len(), 1, "one play: {plays:?}");
    assert_eq!(plays[0]["programme_id"], json!("b006qykl"));
    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("play_audio"));
    assert_eq!(envelope["error"], Value::Null);
    let result = &envelope["result"];
    assert_eq!(result["programme"], json!("in our time"));
    assert!(result.get("tier").is_some(), "tier key present: {result}");
    assert_eq!(result["source"], json!("tier1"));
    assert_eq!(result["state"], json!("playing"));
    assert!(result["title"].is_string(), "title: {result}");
    assert_eq!(result["chosen_programme_id"], json!("b006qykl"));
    assert_no_stream_url(&envelope);
}

// spec: mcp-tool-surface/play-audio-for-a-non-curated-brand-still-resolves-via-tier-3
#[tokio::test]
async fn play_audio_non_curated_brand_delegates_to_resolver_merged_path_and_plays_tier3_pick() {
    let resolver = MockServer::start().await;
    mount_idle_state(&resolver).await;
    let basic = contract("resolve-candidates/basic");
    // The orchestrator half: what the resolver's merged search answers for a
    // name outside the curated catalog (a Tier 3 hit) is proven against the
    // real resolver in
    // resolver/tests/unit/mcpToolSurfaceNonCuratedBrandMergedTier3Search.test.ts.
    let tier3 = basic["candidates"][1]
        .clone()
        .with_field("programme_id", json!("b0bkc9n5"))
        .with_field("title", json!("The Kitchen Cabinet"))
        .with_field("href", json!("https://www.bbc.co.uk/programmes/b0bkc9n5"))
        .with_field("source", json!("tier3"))
        .with_field("score", json!(1.0));
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            basic
                .with_field("query", json!("the kitchen cabinet"))
                .with_field("candidates", json!([tier3])),
        ))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier3")
                .with_field("programme_id", json!("b0bkc9n5"))
                .with_field("title", json!("The Kitchen Cabinet")),
        ))
        .mount(&resolver)
        .await;
    let base = spawn_orchestrator(resolver.uri(), true).await;

    let (status, envelope) = post_tool(
        &base,
        "play_audio",
        json!({ "name": "the kitchen cabinet", "heard_text": "play the kitchen cabinet" }),
    )
    .await;

    // Not a 404 unknown_entity for a name outside the curated catalog.
    assert_eq!(status, StatusCode::OK, "{envelope}");
    assert_ne!(envelope["error"]["kind"], json!("unknown_entity"));
    // Delegated: the orchestrator consults no catalog of its own; it asks the
    // resolver's candidate search for the name, and plays the pick.
    let resolves = bodies_posted_to(&resolver, "/resolve/candidates").await;
    assert_eq!(resolves.len(), 1, "one candidate search: {resolves:?}");
    assert!(
        resolves[0].to_string().contains("the kitchen cabinet"),
        "candidate search carries the name: {resolves:?}"
    );
    let plays = bodies_posted_to(&resolver, "/play/chosen").await;
    assert_eq!(plays.len(), 1, "one play: {plays:?}");
    assert_eq!(plays[0]["programme_id"], json!("b0bkc9n5"));
    assert_eq!(envelope["ok"], json!(true));
    assert_eq!(envelope["tool"], json!("play_audio"));
    assert_eq!(envelope["result"]["chosen_programme_id"], json!("b0bkc9n5"));
    assert_no_stream_url(&envelope);
}
