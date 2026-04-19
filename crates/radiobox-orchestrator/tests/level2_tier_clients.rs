//! Level 2: Test each tier client in isolation.
//!
//! - Tier 1 (RSS): works from anywhere, no VPN needed
//! - Tier 2 (BBC API): requires auth — needs to go through the browser (TBD)
//! - Tier 3 (vm-service): navigate + /playback/play, confirm canonical playback state

#[path = "common.rs"]
mod common;

use serde_json::{json, Value};

// ── Tier 1: RSS ─────────────────────────────────────────────────

#[tokio::test]
async fn tier1_rss_in_our_time() {
    common::skip_if_no_infra!();
    let client = common::vm_client();

    let url = "https://podcasts.files.bbci.co.uk/b006qykl.rss";
    let resp = client.get(url).send().await.expect("RSS fetch failed");
    assert!(resp.status().is_success(), "RSS returned {}", resp.status());

    let body = resp.bytes().await.unwrap();
    let feed = feed_rs::parser::parse(&body[..]).expect("RSS parse failed");

    assert!(!feed.entries.is_empty(), "RSS feed has no entries");

    // Find an audio URL in the first entry
    let first = &feed.entries[0];
    let title = first
        .title
        .as_ref()
        .map(|t| t.content.as_str())
        .unwrap_or("untitled");

    let mut audio_url = None;
    for media in &first.media {
        for content in &media.content {
            if let Some(ref url) = content.url {
                audio_url = Some(url.to_string());
                break;
            }
        }
    }
    if audio_url.is_none() {
        for link in &first.links {
            if link
                .media_type
                .as_deref()
                .map_or(false, |t| t.starts_with("audio/"))
            {
                audio_url = Some(link.href.clone());
            }
        }
    }

    let url = audio_url.expect("no audio URL found in first RSS entry");
    assert!(
        url.contains(".mp3") || url.contains("mediaselector"),
        "audio URL doesn't look right: {url}"
    );

    println!("Latest episode: {title}");
    println!("Audio URL: {url}");
}

#[tokio::test]
async fn tier1_rss_nonexistent_returns_404() {
    common::skip_if_no_infra!();
    let client = common::vm_client();

    let url = "https://podcasts.files.bbci.co.uk/zzz_does_not_exist.rss";
    let resp = client.get(url).send().await.expect("RSS fetch failed");
    assert_eq!(resp.status().as_u16(), 404);
}

// ── Tier 3: vm-service browser ──────────────────────────────────

#[tokio::test]
async fn tier3_navigate_and_play_radio4() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::vm_service_url();

    // Navigate directly to Radio 4 live — use page.reload via fresh navigate
    // to clear any previous player state (SMP error overlays from station switches)
    let resp = client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": "https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm" }))
        .send()
        .await
        .expect("navigate failed");
    assert!(resp.status().is_success());
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    // Trigger playback via contract endpoint.
    let mut play_ok = false;
    for attempt in 1..=3 {
        let resp = client
            .post(format!("{base}/playback/play"))
            .send()
            .await
            .expect("playback request failed");

        if resp.status().is_success() {
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let state = body["state"].as_str().unwrap_or("unknown");
            assert!(
                state == "playing" || state == "loading",
                "expected playing/loading from /playback/play, got: {body}"
            );
            play_ok = true;
            break;
        }
        println!("/playback/play attempt {attempt} failed, reloading page...");
        client
            .post(format!("{base}/navigate"))
            .json(&json!({ "url": "https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm" }))
            .send()
            .await
            .ok();
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
    assert!(play_ok, "could not trigger /playback/play after 3 attempts");

    // Poll canonical playback state for confirmation.
    let mut is_playing = false;
    for attempt in 1..=4 {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;

        let resp = client
            .get(format!("{base}/playback/state"))
            .send()
            .await
            .expect("/playback/state failed");

        let body: Value = resp.json().await.unwrap();
        let state = body["state"].as_str().unwrap_or("");

        if state == "playing" || state == "loading" {
            is_playing = true;
            println!("Playback confirmed on attempt {attempt}");
            break;
        }
        println!("Attempt {attempt}: playback state is '{state}', retrying...");
    }

    assert!(is_playing, "playback didn't start after 12 seconds");

    println!("Tier 3 playback confirmed via /playback/state");
}

#[tokio::test]
async fn tier3_search_desert_island_discs() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::vm_service_url();

    let resp = client
        .post(format!("{base}/search"))
        .json(&json!({ "query": "desert island discs" }))
        .send()
        .await
        .expect("search failed");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    let snapshot = body["snapshot"].as_str().unwrap_or("");

    assert!(
        snapshot.to_lowercase().contains("desert island"),
        "search results don't mention desert island discs:\n{}",
        &snapshot[..snapshot.len().min(1000)]
    );

    println!("Search returned results containing 'desert island'");
}

// ── Tier 2: MediaSelector via browser proxy ─────────────────────
//
// Level 1 tests proved that MediaSelector requires browser cookies.
// So Tier 2 for live radio needs to go through the browser's fetch.
// This test verifies the approach: orchestrator asks vm-service to
// fetch the MediaSelector URL, gets back an HLS stream URL.

#[tokio::test]
async fn tier2_via_browser_fetch_radio4() {
    common::skip_if_no_infra!();
    let client = common::vm_client();
    let base = common::vm_service_url();

    // Navigate to BBC Sounds first (so cookies are in scope)
    client
        .post(format!("{base}/navigate"))
        .json(&json!({ "url": "https://www.bbc.co.uk/sounds" }))
        .send()
        .await
        .expect("navigate failed");

    // Use /evaluate to fetch MediaSelector from inside the browser
    let station_id = "bbc_radio_fourfm";
    let ms_url = format!(
        "https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:{station_id}/format/json/cors/1"
    );

    let script = format!(
        r#"fetch("{ms_url}").then(r => r.json()).then(d => JSON.stringify(d))"#
    );

    let resp = client
        .post(format!("{base}/evaluate"))
        .json(&json!({ "script": script }))
        .send()
        .await
        .expect("evaluate failed");

    assert!(resp.status().is_success());

    let body: Value = resp.json().await.unwrap();
    let inner: Value =
        serde_json::from_str(body["result"].as_str().expect("no result")).expect("bad JSON");

    let media = inner["media"]
        .as_array()
        .expect("no media array in response");

    // Extract first HTTPS HLS URL
    let mut hls_url: Option<String> = None;
    for m in media {
        for conn in m["connection"].as_array().unwrap_or(&vec![]) {
            if conn["transferFormat"].as_str() == Some("hls")
                && conn["protocol"].as_str() == Some("https")
            {
                hls_url = Some(conn["href"].as_str().unwrap().to_string());
                break;
            }
        }
        if hls_url.is_some() {
            break;
        }
    }

    let url = hls_url.expect("no HTTPS HLS stream found");
    assert!(url.ends_with(".m3u8"), "HLS URL doesn't end with .m3u8: {url}");
    assert!(
        url.contains("bbc_radio_fourfm"),
        "HLS URL doesn't contain station ID: {url}"
    );

    println!("Tier 2 via browser: {url}");

    // Verify the HLS URL is actually reachable (through the proxy)
    if let Some(proxy_url) = common::socks_proxy() {
        let proxy = reqwest::Proxy::all(&proxy_url).unwrap();
        let proxy_client = reqwest::Client::builder().proxy(proxy).build().unwrap();

        let stream_resp = proxy_client.get(&url).send().await;
        match stream_resp {
            Ok(r) => {
                assert!(
                    r.status().is_success(),
                    "HLS URL returned {}",
                    r.status()
                );
                println!("HLS stream reachable via SOCKS proxy");
            }
            Err(e) => println!("HLS stream not reachable via proxy (may need direct): {e}"),
        }
    }
}
