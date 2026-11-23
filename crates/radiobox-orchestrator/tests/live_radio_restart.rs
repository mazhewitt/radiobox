//! live-radio: "restart the programme" at the edge of the rewind window.
//!
//! The orchestrator half of the scenario: from the schedule, a programme that
//! started 5 h 50 min ago becomes a `relative_back_from_live` seek of about
//! 21 000 s, and a resolver that lands there makes the restart succeed (not
//! "fell short", not out of buffer). The resolver half (a 21 000 s rewind in
//! a 6 h snapshot lands on target) is in
//! resolver/tests/unit/playback-behaviour/liveRadio.test.ts.

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::playback_ops::restart::{restart, RestartOutcome};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::resolve::{Programme, Schedule};
use radiobox_orchestrator::server::ServerState;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const STATION: &str = "bbc_radio_fourfm";
/// 5 h 50 min.
const PROGRAMME_AGE_S: i64 = 5 * 3600 + 50 * 60;

// spec: live-radio/programme-restart-at-the-edge-of-the-rewind-window
#[tokio::test]
async fn restart_of_a_programme_that_started_5h50_ago_seeks_to_its_start() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    // The resolver's rewind manifest carries 6 h, so it lands on the target.
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("seek/rewind-from-live").with_field("rewound_s", json!(PROGRAMME_AGE_S)),
        ))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = ServerState::new(Config {
        dry_run: false,
        resolver_url: resolver.uri(),
        ..Config::test_default()
    })
    .expect("state");
    let now = chrono::Utc::now();
    let schedule = Schedule {
        programmes: vec![Programme {
            pid: "m000edge".to_string(),
            title: "The Long Programme".to_string(),
            start_time: now - chrono::Duration::seconds(PROGRAMME_AGE_S),
            end_time: now + chrono::Duration::minutes(10),
        }],
    };
    state
        .schedule_cache
        .write()
        .await
        .insert(STATION.to_string(), now.date_naive(), schedule);

    let outcome = restart(&state).await.expect("restart should succeed");

    let seeks: Vec<serde_json::Value> = resolver
        .received_requests()
        .await
        .expect("recorded requests")
        .iter()
        .filter(|r| r.url.path() == "/seek")
        .map(|r| serde_json::from_slice(&r.body).expect("seek body is JSON"))
        .collect();
    assert_eq!(seeks.len(), 1, "seeks: {seeks:?}");
    assert_eq!(seeks[0]["mode"], json!("relative_back_from_live"));
    let position_s = seeks[0]["position_s"].as_i64().expect("position_s");
    assert!(
        (PROGRAMME_AGE_S..=PROGRAMME_AGE_S + 2).contains(&position_s),
        "position_s={position_s}"
    );
    assert_eq!(
        outcome,
        RestartOutcome::BbcLiveOk {
            rewound_s: PROGRAMME_AGE_S as u32,
            programme_title: "The Long Programme".to_string(),
            fell_short: false,
        }
    );
}
