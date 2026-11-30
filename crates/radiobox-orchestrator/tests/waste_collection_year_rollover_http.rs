//! Year-rollover through `/say`: a registry built once (as at boot) and
//! pinned to an end-of-year "today" answers from the next embedded
//! year's calendar, and still answers after "today" moves into January.

mod http_common;

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::NaiveDate;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::waste_schedule::{EmbeddedYamlLoader, StreamLoaderRegistry};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

async fn spoken_on(today: NaiveDate, utterance: &str) -> String {
    // Built the way server.rs builds it, at a December boot.
    let registry = StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::at_boot(d(2026, 12, 1))))
        .with_today(today);
    let state = ServerState::new(test_config())
        .expect("server state")
        .with_waste_loader_registry(Arc::new(registry));
    let (status, json) = post_say_text(router(state), utterance).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["tool"].as_str(), Some("waste_collection_query"), "got: {json}");
    assert_eq!(json["result"]["today"].as_str(), Some(today.to_string().as_str()), "got: {json}");
    json["result"]["spoken"].as_str().unwrap_or("").to_string()
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/next-karton-after-the-last-date-of-the-year
#[tokio::test(flavor = "multi_thread")]
async fn next_cardboard_asked_in_december_names_january_2027() {
    let _guard = env_guard();
    let spoken = spoken_on(d(2026, 12, 4), "When is the next cardboard collection?").await;
    assert!(spoken.contains("14th of January"), "spoken: {spoken}");
}

// spec-pending (link on archive of waste-schedule-year-rollover): waste-collection-schedule/year-chosen-when-the-question-is-asked
#[tokio::test(flavor = "multi_thread")]
async fn december_boot_answers_a_january_question() {
    let _guard = env_guard();
    let spoken = spoken_on(d(2027, 1, 4), "When is the next cardboard collection?").await;
    assert!(spoken.contains("14th of January"), "spoken: {spoken}");
}
