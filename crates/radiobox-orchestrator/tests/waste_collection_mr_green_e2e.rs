//! E2E tests for the Mr. Green branch of `WasteCollectionSkill`.
//!
//! Each test boots a `ServerState` with `test_config()`, swaps the
//! default registry for one wired against a deterministic
//! `FakeMrGreenClient`, and exercises the skill through `/say` so the
//! full claim → dispatch path runs.

mod http_common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::StatusCode;
use chrono::NaiveDate;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::mr_green_loader::{MrGreenApiLoader, MrGreenClient};
use radiobox_orchestrator::waste_schedule::{
    EmbeddedYamlLoader, LoadError, StreamLoaderRegistry, WasteScheduleSet,
};

/// Local fake client — integration tests can't reach the in-crate
/// `#[cfg(test)]` test double, so each test file defines its own.
struct E2eFakeMrGreenClient {
    outcome: Mutex<Result<Vec<NaiveDate>, LoadError>>,
}

impl E2eFakeMrGreenClient {
    fn with_dates(dates: Vec<NaiveDate>) -> Self {
        Self {
            outcome: Mutex::new(Ok(dates)),
        }
    }

    fn with_error(err: LoadError) -> Self {
        Self {
            outcome: Mutex::new(Err(err)),
        }
    }
}

#[async_trait]
impl MrGreenClient for E2eFakeMrGreenClient {
    async fn fetch_pickup_dates(&self) -> Result<Vec<NaiveDate>, LoadError> {
        self.outcome.lock().unwrap().clone()
    }
}

/// Fixed "today" (Monday) so the municipal answers never depend on the
/// real clock or on which years are embedded.
fn e2e_today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 1).unwrap()
}

fn registry_with_client(client: E2eFakeMrGreenClient) -> Arc<StreamLoaderRegistry> {
    let yaml = EmbeddedYamlLoader::from_set(WasteScheduleSet::embedded());
    Arc::new(
        StreamLoaderRegistry::new(Box::new(yaml))
            .with_mr_green(Box::new(MrGreenApiLoader::new(client)))
            .with_today(e2e_today()),
    )
}

// Stamp every reply via the skill's regex-claim path (no LLM needed).
// The `/say` handler calls the same router as `/listen`, so the regex
// is exercised end-to-end including registry → render → SkillOutcome.

// spec: waste-collection-schedule/mr-green-en-phrasing
#[tokio::test(flavor = "multi_thread")]
async fn e2e_mr_green_next_day_returns_fake_date() {
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");
    let client = E2eFakeMrGreenClient::with_dates(vec![
        NaiveDate::from_ymd_opt(2099, 6, 6).unwrap(),
        NaiveDate::from_ymd_opt(2099, 6, 20).unwrap(),
    ]);
    let state = state.with_waste_loader_registry(registry_with_client(client));
    let app = router(state);

    let (status, json) = post_say_text(app, "When is the next Mr Green day?").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["tool"].as_str(),
        Some("waste_collection_query"),
        "got: {json}"
    );
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert!(spoken.contains("Mr. Green"), "spoken: {spoken}");
    assert!(spoken.contains("6th"), "spoken: {spoken}");
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_mr_green_pickup_phrasing_returns_fake_date() {
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");
    let client =
        E2eFakeMrGreenClient::with_dates(vec![NaiveDate::from_ymd_opt(2099, 6, 6).unwrap()]);
    let state = state.with_waste_loader_registry(registry_with_client(client));
    let app = router(state);

    let (status, json) = post_say_text(app, "When is the next Mr Green pickup?").await;
    assert_eq!(status, StatusCode::OK);
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert!(spoken.contains("Mr. Green"), "spoken: {spoken}");
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_mr_green_count_month_lists_dates() {
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");
    // Two dates in the pinned month.
    let first = e2e_today() + chrono::Duration::days(1);
    let second = e2e_today() + chrono::Duration::days(2);
    let client = E2eFakeMrGreenClient::with_dates(vec![first, second]);
    let state = state.with_waste_loader_registry(registry_with_client(client));
    let app = router(state);

    let (status, json) = post_say_text(app, "How many Mr Green days this month?").await;
    assert_eq!(status, StatusCode::OK);
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert!(
        spoken.starts_with("There are 2 Mr. Green pickups this month"),
        "spoken: {spoken}"
    );
}

// spec: waste-collection-schedule/mr-green-network-timeout
#[tokio::test(flavor = "multi_thread")]
async fn e2e_mr_green_network_failure_uses_brand_message() {
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");
    let client = E2eFakeMrGreenClient::with_error(LoadError::Network);
    let state = state.with_waste_loader_registry(registry_with_client(client));
    let app = router(state);

    let (status, json) = post_say_text(app, "When is the next Mr Green day?").await;
    assert_eq!(status, StatusCode::OK);
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert_eq!(spoken, "I can't reach Mr. Green right now.");
}

// spec: waste-collection-schedule/failure-isolation-mr-green-down-does-not-break-cardboard-query
#[tokio::test(flavor = "multi_thread")]
async fn e2e_cardboard_unaffected_by_mr_green_failure() {
    // Regression: a Mr. Green outage MUST NOT poison municipal answers.
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");
    let client = E2eFakeMrGreenClient::with_error(LoadError::Network);
    let state = state.with_waste_loader_registry(registry_with_client(client));
    let app = router(state);

    let (status, json) = post_say_text(app, "When is the next cardboard collection?").await;
    assert_eq!(status, StatusCode::OK);
    let spoken = json["result"]["spoken"].as_str().unwrap_or("");
    assert!(!spoken.contains("Mr. Green"), "spoken: {spoken}");

    // Isolation: the same answer as with Mr. Green healthy, whatever the
    // municipal data says on the pinned date.
    let healthy = ServerState::new(test_config()).expect("server state").with_waste_loader_registry(
        registry_with_client(E2eFakeMrGreenClient::with_dates(vec![e2e_today()])),
    );
    let (_, healthy_json) = post_say_text(router(healthy), "When is the next cardboard collection?").await;
    assert_eq!(json["result"]["spoken"], healthy_json["result"]["spoken"]);
    assert!(spoken.contains("Cardboard"), "pinned date has a cardboard answer: {spoken}");
}

