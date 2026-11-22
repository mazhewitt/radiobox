//! Regression test for `.scratch/a10-eq-rearm-after-power-cycle`: the A10
//! ships EQ globally OFF after every power-cycle/reboot. The orchestrator
//! must re-arm it (`EQOn` + `EQLoad`) on every play — even when the content
//! classification is unchanged from the previous play. A stale
//! "last profile == next profile" dedupe must never suppress the send,
//! or the speaker stays flat after a power-cycle until the user switches
//! content class.

mod http_common;

use http_common::{env_guard, test_config};
use radiobox_orchestrator::eq::EqProfile;
use radiobox_orchestrator::server::ServerState;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

// spec: content-aware-eq/consecutive-same-profile-plays-each-re-apply-the-eq
// spec: content-aware-eq/eq-re-arms-after-a-speaker-power-cycle
#[tokio::test]
async fn a10_eq_is_reapplied_on_every_play_even_when_profile_is_unchanged() {
    let _guard = env_guard();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "EQOn"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
        .mount(&server)
        .await;
    // wiremock decodes %20 -> space when matching query_param values.
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "EQLoad:Spoken Word"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
        .mount(&server)
        .await;

    let mut cfg = test_config();
    cfg.subsystems.eq.enabled = true;
    cfg.subsystems.eq.host = server.uri().trim_start_matches("http://").to_string();
    let state = ServerState::new(cfg).expect("server state");

    // apply_content_eq fires a spawned task; poll for the wiremock hit
    // count to reach `want` instead of racing a fixed sleep.
    async fn wait_for_requests(server: &MockServer, want: usize) -> usize {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let count = server
                .received_requests()
                .await
                .map(|r| r.len())
                .unwrap_or(0);
            if count >= want || std::time::Instant::now() > deadline {
                return count;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    // First play: must send EQOn+EQLoad. Wait for it to land on the wire
    // before the second play so the two spawned apply tasks can't interleave
    // in a way that would spuriously pass even with a dedupe intact.
    state.apply_content_eq(EqProfile::Voice).await;
    let count_after_first = wait_for_requests(&server, 2).await;
    assert_eq!(
        count_after_first, 2,
        "expected EQOn+EQLoad sent for the first play, got {count_after_first}"
    );

    // Second play, SAME content class — simulates a play before and after
    // an A10 power-cycle where the orchestrator's cached classification
    // never changed. It must also hit the wire; the old `needs_apply`
    // dedupe suppressed it.
    state.apply_content_eq(EqProfile::Voice).await;
    let count_after_second = wait_for_requests(&server, 4).await;
    assert_eq!(
        count_after_second, 4,
        "expected EQOn+EQLoad sent again for the second (same-profile) play, got {count_after_second}"
    );
}
