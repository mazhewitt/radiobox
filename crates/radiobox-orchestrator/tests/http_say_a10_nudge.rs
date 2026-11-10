//! `.scratch/wake-warmup-boop-race/04`: unprompted speech (`POST /say`)
//! nudges the A10's line-in gate before dispatch — best-effort, never
//! delaying or failing the turn.

mod http_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::json;
use tokio::io::AsyncReadExt;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn say_with_a10(a10_host: &str) -> StatusCode {
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let mut cfg = test_config();
    cfg.subsystems.eq.gate_nudge_enabled = true;
    cfg.subsystems.eq.host = a10_host.to_string();
    let state = ServerState::new(cfg).expect("server state");
    let (status, _) = post_say_text(router(state), "stop").await;
    status
}

async fn resume_count(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.query().unwrap_or("").contains("setPlayerCmd:resume"))
        .count()
}

#[tokio::test]
async fn say_nudges_a10_stopped_on_line_in() {
    let _guard = env_guard();
    let a10 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "getPlayerStatus"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"status":"stop","mode":"60"}"#),
        )
        .mount(&a10)
        .await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "setPlayerCmd:resume"))
        .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
        .mount(&a10)
        .await;
    let host = a10.uri().trim_start_matches("http://").to_string();

    assert_eq!(say_with_a10(&host).await, StatusCode::OK);

    // The nudge is detached — poll for it rather than asserting vacuously.
    let deadline = Instant::now() + Duration::from_secs(5);
    while resume_count(&a10).await == 0 {
        assert!(Instant::now() < deadline, "no resume reached the A10");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(resume_count(&a10).await, 1);
}

/// A10 stub that accepts `getPlayerStatus` and never answers, recording when
/// the request arrives and when the client gives up on it (connection
/// closed). Non-HTTP connections (the https leg's TLS hello) are dropped at
/// once so the nudge reaches its http fallback.
struct HungA10 {
    host: String,
    received: Arc<AtomicUsize>,
    abandoned: Arc<AtomicUsize>,
}

async fn spawn_hung_a10() -> HungA10 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let received = Arc::new(AtomicUsize::new(0));
    let abandoned = Arc::new(AtomicUsize::new(0));
    let (r, a) = (received.clone(), abandoned.clone());
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (r, a) = (r.clone(), a.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if !buf[..n].starts_with(b"GET ") {
                    return;
                }
                if String::from_utf8_lossy(&buf[..n]).contains("getPlayerStatus") {
                    r.fetch_add(1, Ordering::SeqCst);
                }
                // Hold without answering until the client hangs up.
                while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
                a.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    HungA10 {
        host,
        received,
        abandoned,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hung_a10_does_not_delay_say() {
    let _guard = env_guard();
    let a10 = spawn_hung_a10().await;

    assert_eq!(say_with_a10(&a10.host).await, StatusCode::OK);
    // /say returned while the nudge's A10 request was still unanswered: an
    // awaited nudge would only let /say go after giving up on it.
    let abandoned_at_return = a10.abandoned.load(Ordering::SeqCst);

    let deadline = Instant::now() + Duration::from_secs(5);
    while a10.received.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < deadline,
            "no getPlayerStatus reached the A10"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        abandoned_at_return, 0,
        "/say waited for the A10 nudge to time out"
    );
}
