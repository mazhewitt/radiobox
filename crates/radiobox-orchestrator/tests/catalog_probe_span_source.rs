//! `orch.catalog_probe` carries `attrs.source` — the corpus the probe's match
//! came from (search-improvements/11 unit 2, `latency-observability`).
//!
//! Its own test binary on purpose: span capture is a thread-local hook, and
//! log/span-capture tests flake when they share a binary with siblings.

mod http_common;

use http_common::*;
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test(flavor = "multi_thread")]
async fn a_programmes_index_hit_records_its_source_on_the_probe_span() {
    let _guard = env_guard();

    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/catalog/match"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("catalog-match/programmes-index")),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .mount(&resolver)
        .await;

    let cfg = Config {
        resolver_url: resolver.uri(),
        ..test_config()
    };
    let app = router(ServerState::new(cfg).expect("server state"));

    test_capture_start();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            let _ = post_say_text(app, "play the world at one").await;
        });
    });
    let lines = test_capture_take();

    let probes: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "orch.catalog_probe")
        .collect();
    assert_eq!(probes.len(), 1, "expected one probe span; lines={lines:?}");
    assert_eq!(probes[0]["attrs"]["outcome"], json!("routed"), "{}", probes[0]);
    assert_eq!(
        probes[0]["attrs"]["source"],
        json!("programmes_index"),
        "{}",
        probes[0]
    );
}
