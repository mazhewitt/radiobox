//! browser-control: the orchestrator's Tier 3 entry is the resolver's
//! canonical play surface. A `play_audio` MCP call is driven end to end
//! against a contract-shaped resolver stub that also answers every other
//! path, so a request to a browser primitive (`/navigate`, `/playback/*`, …)
//! or the debug side door `POST /resolve` would be recorded, not refused.

mod mcp_contract_common;

use serde_json::{json, Value};
use wiremock::matchers::{any, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use mcp_contract_common::{json_post, lock_env, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

/// The resolver's canonical content surface plus its playback transport.
const CANONICAL: &[&str] = &[
    "/resolve/candidates",
    "/resolve/chosen",
    "/play",
    "/play/chosen",
    "/pause",
    "/unpause",
    "/stop",
    "/state",
    "/seek",
];

const FORBIDDEN: &[&str] = &[
    "/resolve",
    "/navigate",
    "/action",
    "/snapshot",
    "/evaluate",
    "/playback/play",
    "/playback/pause",
    "/playback/stop",
    "/playback/state",
    "/resolve/on-demand",
];

#[tokio::test]
async fn play_audio_reaches_the_resolver_only_on_canonical_routes_never_browser_primitives() {
    let _guard = lock_env();
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("resolve-candidates/basic")),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier1-by-pid")),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .mount(&resolver)
        .await;
    // Anything else answers 200 so a stray call is recorded, not short-circuited.
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({ "name": "more or less", "heard_text": "play more or less" }),
    )
    .await;
    assert!(status.is_success(), "status {status}, body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");

    let paths: Vec<String> = resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert!(
        paths.iter().any(|p| p == "/play" || p == "/play/chosen"),
        "play_audio never started playback on the canonical surface: {paths:?}"
    );
    for p in &paths {
        assert!(!FORBIDDEN.contains(&p.as_str()), "orchestrator posted to {p}: {paths:?}");
        assert!(CANONICAL.contains(&p.as_str()), "non-canonical resolver path {p}: {paths:?}");
    }
}

/// The Tier 3 path proper: with ranked on-demand on, the resolver's only
/// candidate is its Tier 3 one, so the ranked pick is a Tier 3 brand and
/// playback goes through `/play/chosen` with that candidate. Every resolver
/// call still lands on the canonical surface.
// spec: browser-control/orchestrator-s-tier-3-entry-is-the-resolver-s-canonical-play-surface
#[tokio::test]
async fn play_audio_on_a_tier3_pick_reaches_the_resolver_only_on_canonical_routes() {
    let _guard = lock_env();
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_ON_DEMAND_RANKING", "1");
    // The lone Tier 3 candidate (score 0.61) is taken on the deterministic
    // fast path, so no LLM ranker is consulted.
    env.set("RADIOBOX_RANK_HIGH_CONFIDENCE", "0.5");
    let resolver = MockServer::start().await;
    let basic = contract("resolve-candidates/basic");
    let tier3_only: Vec<Value> = basic["candidates"]
        .as_array()
        .expect("candidates array")
        .iter()
        .filter(|c| c["source"] == "tier3")
        .cloned()
        .collect();
    assert_eq!(tier3_only.len(), 1, "contract carries one tier3 candidate: {basic}");
    let tier3_pid = tier3_only[0]["programme_id"].clone();
    Mock::given(method("POST"))
        .and(path("/resolve/candidates"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(basic.with_field("candidates", Value::Array(tier3_only))),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier3")))
        .mount(&resolver)
        .await;
    // Anything else answers 200 so a stray call is recorded, not short-circuited.
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play-chosen/tier3")))
        .mount(&resolver)
        .await;

    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;
    let (status, body) = json_post(
        &orchestrator.base_url,
        "/mcp/tools/play_audio",
        json!({
            "name": "more or less behind the stats",
            "heard_text": "play more or less behind the stats"
        }),
    )
    .await;
    assert!(status.is_success(), "status {status}, body: {body}");
    assert_eq!(body["ok"], Value::Bool(true), "body: {body}");

    let requests = resolver.received_requests().await.unwrap_or_default();
    let paths: Vec<String> = requests.iter().map(|r| r.url.path().to_string()).collect();
    let chosen: Vec<Value> = requests
        .iter()
        .filter(|r| r.url.path() == "/play/chosen")
        .map(|r| serde_json::from_slice(&r.body).expect("play/chosen body is JSON"))
        .collect();
    assert_eq!(chosen.len(), 1, "one Tier 3 play on /play/chosen: {paths:?}");
    assert_eq!(chosen[0]["source"], "tier3", "chosen body: {}", chosen[0]);
    assert_eq!(chosen[0]["programme_id"], tier3_pid, "chosen body: {}", chosen[0]);
    for p in &paths {
        assert!(!FORBIDDEN.contains(&p.as_str()), "orchestrator posted to {p}: {paths:?}");
        assert!(CANONICAL.contains(&p.as_str()), "non-canonical resolver path {p}: {paths:?}");
    }
}
