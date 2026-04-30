//! Level 0: Verify the resolver is reachable and the browser works.
//!
//! These are the foundation — if these fail, nothing above will work.
//! Tests run sequentially (shared browser state) and each navigates fresh.

#[path = "common.rs"]
mod common;

use serde_json::{json, Value};

const RADIO4_URL: &str = "https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm";

#[tokio::test]
async fn l0_00_health_vpn_matches_optional_expectation() {
    common::skip_if_no_infra!();
    let expected = match std::env::var("EXPECT_VPN_CONNECTED") {
        Ok(v) => Some(v == "1" || v.eq_ignore_ascii_case("true")),
        Err(_) => None,
    };
    if expected.is_none() {
        eprintln!("EXPECT_VPN_CONNECTED not set; skipping expectation check");
        return;
    }

    let client = common::vm_client();
    let base = common::resolver_url();
    let resp = client
        .get(format!("{base}/health"))
        .send()
        .await
        .expect("resolver unreachable — is the VM running?");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    let connected = body["vpn"]["connected"]
        .as_bool()
        .expect("vpn.connected must be boolean");

    assert_eq!(
        connected,
        expected.unwrap(),
        "vpn readiness mismatch (set EXPECT_VPN_CONNECTED accordingly): {body}"
    );
}

#[tokio::test]
async fn l0_01_health_reports_browser_ready() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::resolver_url();

    let resp = client
        .get(format!("{base}/health"))
        .send()
        .await
        .expect("resolver unreachable — is the VM running?");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["browser"]["running"], true,
        "browser not running: {body}"
    );
    assert!(body["vpn"].is_object(), "vpn field missing: {body}");
}

#[tokio::test]
async fn l0_01a_status_reports_page_and_playback() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::resolver_url();

    let resp = client
        .get(format!("{base}/status"))
        .send()
        .await
        .expect("resolver unreachable — is the VM running?");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    assert!(body["session"].is_object(), "session field missing: {body}");
    assert!(body["page"].is_object(), "page field missing: {body}");
    assert!(
        body["playback"].is_object(),
        "playback field missing: {body}"
    );
}

#[tokio::test]
async fn l0_02_navigate_to_radio4_live_page() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::resolver_url();

    let resp = client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": RADIO4_URL }))
        .send()
        .await
        .expect("resolver unreachable");

    assert!(
        resp.status().is_success(),
        "navigate returned HTTP {}",
        resp.status()
    );

    let body: Value = resp.json().await.unwrap();
    let title = body["title"].as_str().unwrap_or("");
    assert!(
        title.contains("Radio 4"),
        "expected Radio 4 in title, got: {title}"
    );
}

#[tokio::test]
async fn l0_03_snapshot_radio4_has_play_or_pause() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::resolver_url();

    // Navigate fresh
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": RADIO4_URL }))
        .send()
        .await
        .expect("navigate failed");

    let resp = client
        .post(format!("{base}/snapshot"))
        .json(&json!({ "selector": "main" }))
        .send()
        .await
        .expect("snapshot failed");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    let snapshot = body["snapshot"].as_str().unwrap_or("");

    // The button is either "Play" or "Pause" depending on playback state
    let has_playback_button =
        snapshot.contains("button \"Play\"") || snapshot.contains("button \"Pause\"");
    assert!(
        has_playback_button,
        "expected Play or Pause button in a11y tree, got:\n{}",
        &snapshot[..snapshot.len().min(500)]
    );
}

#[tokio::test]
async fn l0_04_click_play_succeeds() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::resolver_url();

    // Navigate fresh
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": RADIO4_URL }))
        .send()
        .await
        .expect("navigate failed");

    // Check current state — might already be playing
    let snap_resp = client
        .post(format!("{base}/snapshot"))
        .json(&json!({ "selector": "main" }))
        .send()
        .await
        .expect("snapshot failed");
    let snap_body: Value = snap_resp.json().await.unwrap();
    let snapshot = snap_body["snapshot"].as_str().unwrap_or("");

    // Determine which button to click
    let button_name = if snapshot.contains("button \"Pause\"") {
        // Already playing — pause first, then play
        client
            .post(format!("{base}/action"))
            .json(&json!({ "role": "button", "name": "Pause" }))
            .send()
            .await
            .expect("pause action failed");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        "Play"
    } else {
        "Play"
    };

    let resp = client
        .post(format!("{base}/action"))
        .json(&json!({ "role": "button", "name": button_name }))
        .send()
        .await
        .expect("action failed");

    assert!(
        resp.status().is_success(),
        "play action returned HTTP {}",
        resp.status()
    );

    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], true, "play action failed: {body}");
}
