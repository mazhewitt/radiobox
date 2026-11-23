//! Mr. Green HTTP-wire tests: the real `ReqwestMrGreenClient` pointed
//! at a local wiremock server, driven through `/say` so the full
//! claim → dispatch → loader → HTTP path runs.

mod http_common;

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::Datelike;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::mr_green_loader::{MrGreenApiLoader, ReqwestMrGreenClient};
use radiobox_orchestrator::waste_schedule::{EmbeddedYamlLoader, StreamLoaderRegistry};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PICKUP_PATH: &str = "/api/system/pickup-dates";

fn registry_against(server: &MockServer) -> Arc<StreamLoaderRegistry> {
    let current_year = chrono::Local::now().date_naive().year();
    let schedule = radiobox_orchestrator::waste_schedule::load_for_year(current_year).map(Arc::new);
    let yaml = EmbeddedYamlLoader::new(schedule);
    let client = ReqwestMrGreenClient::with_endpoint(&format!("{}{PICKUP_PATH}", server.uri()))
        .expect("build reqwest client");
    Arc::new(
        StreamLoaderRegistry::new(Box::new(yaml))
            .with_mr_green(Box::new(MrGreenApiLoader::new(client))),
    )
}

fn future_dates_body() -> serde_json::Value {
    serde_json::json!({
        "success": true,
        "data": [{ "date": ["06. Juni 2099", "20. Juni 2099"] }]
    })
}

async fn mount(server: &MockServer, body: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path(PICKUP_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn received_bodies(server: &MockServer) -> Vec<serde_json::Value> {
    server
        .received_requests()
        .await
        .expect("request recording on")
        .iter()
        .map(|r| serde_json::from_slice(&r.body).expect("JSON body"))
        .collect()
}

// spec: waste-collection-schedule/mr-green-request-body-is-hardcoded
#[tokio::test(flavor = "multi_thread")]
async fn mr_green_request_body_is_hardcoded_regardless_of_utterance() {
    let _guard = env_guard();
    let server = MockServer::start().await;
    mount(&server, future_dates_body()).await;
    let state = ServerState::new(test_config())
        .expect("server state")
        .with_waste_loader_registry(registry_against(&server));

    for utterance in [
        "When is the next Mr Green day?",
        "How many Mr Green days this month?",
    ] {
        let (status, json) = post_say_text(router(state.clone()), utterance).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"].as_str(), Some("waste_collection_query"), "got: {json}");
    }

    let requests = server.received_requests().await.expect("request recording on");
    assert_eq!(requests.len(), 2);
    for r in &requests {
        assert_eq!(r.method.as_str(), "POST");
        assert_eq!(r.url.path(), PICKUP_PATH);
    }
    for body in received_bodies(&server).await {
        assert_eq!(body, serde_json::json!({ "zip": "8700", "type": "biweekly" }));
        assert_eq!(body.as_object().unwrap().len(), 2, "no extra fields: {body}");
    }
}

// spec: waste-collection-schedule/mr-green-empty-data-array
#[tokio::test(flavor = "multi_thread")]
async fn mr_green_empty_data_array_replies_with_failure_message() {
    let _guard = env_guard();
    let server = MockServer::start().await;
    mount(&server, serde_json::json!({ "success": true, "data": [] })).await;
    let state = ServerState::new(test_config())
        .expect("server state")
        .with_waste_loader_registry(registry_against(&server));

    let (status, json) = post_say_text(router(state), "When is the next Mr Green day?").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"].as_str(), Some("waste_collection_query"), "got: {json}");
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert_eq!(spoken, "I can't reach Mr. Green right now.");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

// spec: waste-collection-schedule/fresh-mr-green-api-call-on-every-query
#[tokio::test(flavor = "multi_thread")]
async fn mr_green_each_query_issues_a_fresh_post() {
    let _guard = env_guard();
    let server = MockServer::start().await;
    mount(&server, future_dates_body()).await;
    let state = ServerState::new(test_config())
        .expect("server state")
        .with_waste_loader_registry(registry_against(&server));

    let (_, first) = post_say_text(router(state.clone()), "When is the next Mr Green day?").await;
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // The API's answer changes between queries: a cached first reply
    // would still name the 6th.
    server.reset().await;
    mount(
        &server,
        serde_json::json!({ "success": true, "data": [{ "date": ["13. Juni 2099"] }] }),
    )
    .await;
    let (_, second) = post_say_text(router(state), "When is the next Mr Green day?").await;

    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let first = first["result"]["spoken"].as_str().unwrap_or("").to_string();
    let second = second["result"]["spoken"].as_str().unwrap_or("").to_string();
    assert!(first.contains("6th"), "first: {first}");
    assert!(second.contains("13th"), "second: {second}");
}
