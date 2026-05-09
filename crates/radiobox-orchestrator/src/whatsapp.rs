//! WhatsApp bridge client and item normalization for `add_to_shopping_list`.
//!
//! Bridge surface (verygoodplugins/whatsapp-mcp v0.2.0, Go bridge):
//!     GET  /api/health  → { status, connected, timestamp }   (200 ok / 503 disconnected)
//!     POST /api/send    → body { recipient, message }, returns { success, message }
//! There is NO HTTP `list_chats` endpoint — group enumeration requires
//! reading the bridge's SQLite store directly. See the operator script at
//! `deploy/scripts/whatsapp-list-groups.sh` and design.md D6.

use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct BridgeClient {
    base_url: String,
    http: Client,
}

#[derive(Debug, Serialize)]
struct SendRequest<'a> {
    recipient: &'a str,
    message: &'a str,
}

#[derive(Debug, Deserialize)]
struct SendResponse {
    success: bool,
    message: String,
}

#[derive(Debug, Clone)]
pub enum BridgeError {
    /// Connection refused, timeout, DNS failure, or bridge returned 5xx.
    Unreachable(String),
    /// Bridge accepted the request but reported a send failure (4xx with body, or success=false).
    SendFailed(String),
}

impl BridgeClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        // 3-second timeout per design.md D10: short enough to fail fast for the
        // voice loop, long enough that a healthy bridge always responds in time.
        let http = Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("reqwest client builder should not fail");
        Self {
            base_url: base_url.into(),
            http,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Probe `GET /api/health`. 200 → reachable+connected; 503 → reachable but
    /// not authenticated; any other state → unreachable.
    pub async fn health(&self) -> Result<HealthReport, BridgeError> {
        let url = format!("{}/api/health", self.base_url.trim_end_matches('/'));
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|err| BridgeError::Unreachable(err.to_string()))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status.as_u16() == 200 {
            Ok(HealthReport {
                connected: true,
                status_code: 200,
                body,
            })
        } else if status.as_u16() == 503 {
            Ok(HealthReport {
                connected: false,
                status_code: 503,
                body,
            })
        } else {
            Err(BridgeError::Unreachable(format!(
                "bridge /api/health returned HTTP {status}"
            )))
        }
    }

    /// POST `/api/send` to deliver `text` to `recipient` (a JID or phone number).
    /// Returns the bridge's reply on success; maps connection issues / 5xx to
    /// `Unreachable` and 4xx / `success: false` to `SendFailed`.
    pub async fn send(&self, recipient: &str, text: &str) -> Result<SendOk, BridgeError> {
        let url = format!("{}/api/send", self.base_url.trim_end_matches('/'));
        let resp = self
            .http
            .post(&url)
            .json(&SendRequest {
                recipient,
                message: text,
            })
            .send()
            .await
            .map_err(|err| BridgeError::Unreachable(err.to_string()))?;

        let status = resp.status();
        if status.is_server_error() {
            let body = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Unreachable(format!(
                "bridge POST /api/send returned HTTP {status}: {body}"
            )));
        }

        // The bridge returns 200 with success=true on accepted send, and 4xx
        // (or 200 success=false in some failure paths) with a textual message.
        let body = resp
            .json::<SendResponse>()
            .await
            .map_err(|err| BridgeError::SendFailed(format!("malformed bridge response: {err}")))?;

        if body.success {
            Ok(SendOk {
                bridge_message: body.message,
            })
        } else {
            Err(BridgeError::SendFailed(body.message))
        }
    }
}

#[derive(Debug, Clone)]
pub struct HealthReport {
    pub connected: bool,
    pub status_code: u16,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct SendOk {
    /// Free-text confirmation from the bridge. The bridge does not return a
    /// WhatsApp message ID over HTTP, so the orchestrator surfaces this string
    /// in place of `wa_message_id` for traceability.
    pub bridge_message: String,
}

/// Normalize a shopping-list item before sending. Per design.md D5:
/// 1. Lowercase + trim.
/// 2. Strip leading courtesy prefixes ("could you ", "please ", "can you ").
/// 3. Strip a leading "the " only if length > 4 chars after stripping.
/// 4. Reject empty / single-char results — caller maps to `Validation` error.
pub fn normalize_item(raw: &str) -> Option<String> {
    let mut s = raw.to_lowercase();
    // Collapse all internal whitespace to single spaces.
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");

    // Repeatedly strip courtesy prefixes (covers "could you please add ...").
    let prefixes = [
        "could you ",
        "please ",
        "can you ",
        "would you ",
        "i'd like to ",
        "i would like to ",
        "add ",
    ];
    loop {
        let mut stripped = false;
        for prefix in &prefixes {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    // Conservative leading "the " strip: only if the remainder is still long
    // enough to be a sensible item. "the works" stays "the works".
    if let Some(rest) = s.strip_prefix("the ") {
        if rest.chars().count() >= 4 {
            s = rest.to_string();
        }
    }

    let trimmed = s.trim();
    if trimmed.chars().count() < 2 {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_lowercase_trim() {
        assert_eq!(
            normalize_item("  Spaghetti  ").as_deref(),
            Some("spaghetti")
        );
    }

    #[test]
    fn normalize_strip_courtesy_prefix() {
        assert_eq!(
            normalize_item("could you spaghetti").as_deref(),
            Some("spaghetti")
        );
        assert_eq!(normalize_item("please bread").as_deref(), Some("bread"));
    }

    #[test]
    fn normalize_strip_compound_courtesy() {
        assert_eq!(
            normalize_item("could you please add olive oil").as_deref(),
            Some("olive oil")
        );
    }

    #[test]
    fn normalize_keeps_conjunctions() {
        assert_eq!(
            normalize_item("Spaghetti and tomatoes").as_deref(),
            Some("spaghetti and tomatoes")
        );
    }

    #[test]
    fn normalize_strips_leading_the_when_long_enough() {
        assert_eq!(
            normalize_item("the chocolate biscuits").as_deref(),
            Some("chocolate biscuits")
        );
    }

    #[test]
    fn normalize_keeps_short_the_phrase() {
        // "works" alone is too generic; spec says "do not strip 'the' when the
        // remainder is short". 4 chars is on the boundary.
        assert_eq!(normalize_item("the bin").as_deref(), Some("the bin"));
    }

    #[test]
    fn normalize_rejects_empty() {
        assert_eq!(normalize_item("").as_deref(), None);
        assert_eq!(normalize_item("   ").as_deref(), None);
    }

    #[test]
    fn normalize_rejects_single_char() {
        assert_eq!(normalize_item("a").as_deref(), None);
    }

    #[test]
    fn normalize_collapses_internal_whitespace() {
        assert_eq!(
            normalize_item("could you   Spaghetti  ").as_deref(),
            Some("spaghetti")
        );
    }

    use axum::{routing::post, Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    async fn spawn_stub(handler: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, handler).await;
        });
        (format!("http://{addr}"), task)
    }

    #[tokio::test]
    async fn send_returns_ok_on_success_response() {
        let calls = Arc::new(Mutex::new(0usize));
        let calls_clone = calls.clone();
        let app = Router::new().route(
            "/api/send",
            post(move |Json(body): Json<Value>| {
                let calls = calls_clone.clone();
                async move {
                    *calls.lock().unwrap() += 1;
                    assert_eq!(body["recipient"].as_str(), Some("123@g.us"));
                    assert_eq!(body["message"].as_str(), Some("spaghetti"));
                    Json(json!({ "success": true, "message": "Message sent" }))
                }
            }),
        );

        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let result = client.send("123@g.us", "spaghetti").await.expect("ok");
        assert_eq!(result.bridge_message, "Message sent");
        assert_eq!(*calls.lock().unwrap(), 1);

        task.abort();
    }

    #[tokio::test]
    async fn send_returns_send_failed_on_success_false() {
        let app = Router::new().route(
            "/api/send",
            post(|| async {
                Json(json!({ "success": false, "message": "group not found" }))
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let err = client.send("missing@g.us", "x").await.unwrap_err();
        match err {
            BridgeError::SendFailed(msg) => assert!(msg.contains("group not found")),
            other => panic!("expected SendFailed, got {other:?}"),
        }

        task.abort();
    }

    #[tokio::test]
    async fn send_returns_unreachable_on_5xx() {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api/send",
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "down") }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let err = client.send("x@g.us", "x").await.unwrap_err();
        assert!(matches!(err, BridgeError::Unreachable(_)));

        task.abort();
    }

    #[tokio::test]
    async fn send_returns_unreachable_on_connection_refused() {
        // Bind a port, immediately release it; reqwest will get ECONNREFUSED.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);

        let client = BridgeClient::new(format!("http://{addr}"));
        let err = client.send("x@g.us", "x").await.unwrap_err();
        assert!(matches!(err, BridgeError::Unreachable(_)));
    }

    #[tokio::test]
    async fn health_reports_connected_on_200() {
        let app = Router::new().route(
            "/api/health",
            axum::routing::get(|| async {
                Json(json!({ "status": "ok", "connected": true }))
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let report = client.health().await.expect("ok");
        assert!(report.connected);
        assert_eq!(report.status_code, 200);

        task.abort();
    }

    #[tokio::test]
    async fn health_reports_disconnected_on_503() {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api/health",
            axum::routing::get(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "disconnected", "connected": false })),
                )
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let report = client.health().await.expect("503 still parses as Ok");
        assert!(!report.connected);
        assert_eq!(report.status_code, 503);

        task.abort();
    }

}
