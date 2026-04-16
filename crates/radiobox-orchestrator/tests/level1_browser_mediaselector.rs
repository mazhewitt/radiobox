//! Level 1: Use the browser to probe the MediaSelector API.
//!
//! The browser has an authenticated BBC ID session. We use /evaluate
//! to fetch the MediaSelector API from inside the browser context,
//! capturing the exact URL, auth requirements, and response shape.
//!
//! These tests document what the API actually returns and serve as
//! a baseline: if the BBC changes MediaSelector, these break first.

#[path = "common.rs"]
mod common;

use serde_json::{json, Value};

const MEDIASELECTOR_URL: &str = "https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:bbc_radio_fourfm/format/json/cors/1";

/// Helper: run a JS fetch inside the browser via vm-service /evaluate.
async fn browser_fetch_json(url: &str) -> Value {
    let client = common::vm_client();
    let base = common::vm_service_url();

    let script = format!(
        r#"fetch("{url}").then(r => r.json()).then(d => JSON.stringify(d))"#
    );

    let resp = client
        .post(format!("{base}/evaluate"))
        .json(&json!({ "script": script }))
        .send()
        .await
        .expect("evaluate call failed");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    let result_str = body["result"]
        .as_str()
        .expect("evaluate returned no result");
    serde_json::from_str(result_str).expect("evaluate result is not valid JSON")
}

#[tokio::test]
async fn mediaselector_returns_media_from_browser() {
    common::skip_if_no_infra!();
    // First navigate to BBC Sounds so cookies are in scope
    let client = common::vm_client();
    let base = common::vm_service_url();
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": "https://www.bbc.co.uk/sounds" }))
        .send()
        .await
        .expect("navigate failed");

    let data = browser_fetch_json(MEDIASELECTOR_URL).await;

    assert!(
        data.get("media").is_some(),
        "MediaSelector returned no media array — response: {data}"
    );

    let media = data["media"].as_array().unwrap();
    assert!(!media.is_empty(), "MediaSelector media array is empty");
}

#[tokio::test]
async fn mediaselector_has_hls_stream() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::vm_service_url();
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": "https://www.bbc.co.uk/sounds" }))
        .send()
        .await
        .expect("navigate failed");

    let data = browser_fetch_json(MEDIASELECTOR_URL).await;
    let media = data["media"].as_array().expect("no media array");

    let mut hls_urls: Vec<String> = Vec::new();
    for m in media {
        for conn in m["connection"].as_array().unwrap_or(&vec![]) {
            if conn["transferFormat"].as_str() == Some("hls") {
                if let Some(href) = conn["href"].as_str() {
                    hls_urls.push(href.to_string());
                }
            }
        }
    }

    assert!(
        !hls_urls.is_empty(),
        "no HLS streams found in MediaSelector response"
    );

    // Verify the URL looks like a valid BBC HLS stream
    let first = &hls_urls[0];
    assert!(
        first.contains("bbc_radio_fourfm") && first.ends_with(".m3u8"),
        "HLS URL doesn't look right: {first}"
    );

    println!("Found {} HLS streams. First: {first}", hls_urls.len());
}

#[tokio::test]
async fn mediaselector_without_cookies_fails() {
    common::skip_if_no_infra!();
    // This test documents that the API requires browser cookies.
    // We fetch from the SOCKS proxy (no cookies) to confirm it fails.
    let proxy_url = match common::socks_proxy() {
        Some(p) => p,
        None => {
            println!("SOCKS_PROXY not set, skipping");
            return;
        }
    };

    let proxy = reqwest::Proxy::all(&proxy_url).expect("bad proxy URL");
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .expect("failed to build proxied client");

    let resp = client.get(MEDIASELECTOR_URL).send().await;

    match resp {
        Ok(r) => {
            let body: Value = r.json().await.unwrap_or(json!({}));
            let result = body["result"].as_str().unwrap_or("unknown");
            assert_eq!(
                result, "selectionunavailable",
                "expected selectionunavailable without cookies, got: {body}"
            );
            println!("Confirmed: MediaSelector requires auth cookies (got '{result}' without them)");
        }
        Err(e) => {
            println!("Proxy request failed (expected): {e}");
        }
    }
}

#[tokio::test]
async fn mediaselector_url_pattern_for_other_stations() {
    common::skip_if_no_infra!();
    // Verify the URL pattern works for stations beyond Radio 4
    let client = common::vm_client();
    let base = common::vm_service_url();
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": "https://www.bbc.co.uk/sounds" }))
        .send()
        .await
        .expect("navigate failed");

    let stations = [
        ("bbc_radio_two", "Radio 2"),
        ("bbc_radio_one", "Radio 1"),
        ("bbc_radio_three", "Radio 3"),
    ];

    let mut passed = 0;
    for (station_id, name) in &stations {
        let url = format!(
            "https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:{station_id}/format/json/cors/1"
        );
        let data = browser_fetch_json(&url).await;

        let has_media = data
            .get("media")
            .and_then(|m| m.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);

        if has_media {
            println!("{name}: ok");
            passed += 1;
        } else {
            let result = data["result"].as_str().unwrap_or("unknown");
            println!("{name} ({station_id}): {result} (may be rate-limited or geo-restricted)");
        }
    }
    assert!(
        passed > 0,
        "no stations returned media — MediaSelector may be fully blocked"
    );
}
