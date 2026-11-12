//! WhatsApp bridge client and item normalization for `add_to_shopping_list`.
//!
//! Bridge surface (verygoodplugins/whatsapp-mcp + Radiobox patches, Go bridge):
//!     GET  /api/health  → { status, connected, timestamp, reason? }   (200 ok / 503 disconnected;
//!                         `reason` on 503 is a Radiobox patch)
//!     POST /api/send    → body { recipient, message }, returns { success, message }
//!     POST /api/react   → body { message_id, chat_jid, sender_jid, emoji },
//!                         returns { success, message }. `sender_jid` is the
//!                         JID of the user who SENT the original message — the
//!                         whatsmeow `BuildReaction(chat, sender, id, reaction)`
//!                         signature requires it.
//!                         (Radiobox patch — see deploy/whatsapp/patches/)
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

#[derive(Debug, Serialize)]
struct ReactRequest<'a> {
    message_id: &'a str,
    chat_jid: &'a str,
    /// JID of the user who SENT the original message being reacted to.
    /// `whatsmeow`'s `BuildReaction(chat, sender, id, reaction)` requires
    /// it to construct the protocol Key correctly.
    sender_jid: &'a str,
    emoji: &'a str,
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
                reason: None,
            })
        } else if status.as_u16() == 503 {
            Ok(HealthReport {
                connected: false,
                status_code: 503,
                reason: parse_health_reason(&body),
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

    /// POST `/api/react` to stamp `emoji` on the WhatsApp message identified
    /// by `(chat_jid, message_id)`. The bridge's `whatsmeow` reaction API
    /// (`BuildReaction(chat, sender, id, reaction)`) also requires the
    /// sender JID of the *original* message to build the protocol Key.
    /// Errors map the same way as `send`: 5xx / connection issues →
    /// `Unreachable`, 4xx or `success: false` → `SendFailed`.
    pub async fn react(
        &self,
        message_id: &str,
        chat_jid: &str,
        sender_jid: &str,
        emoji: &str,
    ) -> Result<SendOk, BridgeError> {
        let url = format!("{}/api/react", self.base_url.trim_end_matches('/'));
        let resp = self
            .http
            .post(&url)
            .json(&ReactRequest {
                message_id,
                chat_jid,
                sender_jid,
                emoji,
            })
            .send()
            .await
            .map_err(|err| BridgeError::Unreachable(err.to_string()))?;

        let status = resp.status();
        if status.is_server_error() {
            let body = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Unreachable(format!(
                "bridge POST /api/react returned HTTP {status}: {body}"
            )));
        }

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
    /// `reason` from a 503 body (Radiobox bridge patch:
    /// `client_outdated` | `logged_out` | `disconnected`); `None` when absent.
    pub reason: Option<String>,
}

fn parse_health_reason(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("reason")?
        .as_str()
        .map(str::to_string)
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
            post(|| async { Json(json!({ "success": false, "message": "group not found" })) }),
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
            axum::routing::get(|| async { Json(json!({ "status": "ok", "connected": true })) }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let report = client.health().await.expect("ok");
        assert!(report.connected);
        assert_eq!(report.status_code, 200);

        task.abort();
    }

    #[tokio::test]
    async fn react_returns_ok_on_success_response() {
        let calls = Arc::new(Mutex::new(0usize));
        let calls_clone = calls.clone();
        let app = Router::new().route(
            "/api/react",
            post(move |Json(body): Json<Value>| {
                let calls = calls_clone.clone();
                async move {
                    *calls.lock().unwrap() += 1;
                    assert_eq!(body["message_id"].as_str(), Some("M1"));
                    assert_eq!(body["chat_jid"].as_str(), Some("123@g.us"));
                    assert_eq!(body["sender_jid"].as_str(), Some("alice@s.whatsapp.net"));
                    assert_eq!(body["emoji"].as_str(), Some("\u{25b6}\u{fe0f}"));
                    Json(json!({ "success": true, "message": "Reaction sent" }))
                }
            }),
        );

        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let result = client
            .react("M1", "123@g.us", "alice@s.whatsapp.net", "\u{25b6}\u{fe0f}")
            .await
            .expect("ok");
        assert_eq!(result.bridge_message, "Reaction sent");
        assert_eq!(*calls.lock().unwrap(), 1);

        task.abort();
    }

    #[tokio::test]
    async fn react_returns_send_failed_on_success_false() {
        let app = Router::new().route(
            "/api/react",
            post(|| async {
                Json(json!({ "success": false, "message": "disconnected from whatsapp" }))
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let err = client
            .react("M1", "g@g.us", "alice@s.whatsapp.net", "X")
            .await
            .unwrap_err();
        match err {
            BridgeError::SendFailed(msg) => assert!(msg.contains("disconnected")),
            other => panic!("expected SendFailed, got {other:?}"),
        }

        task.abort();
    }

    #[tokio::test]
    async fn react_returns_unreachable_on_5xx() {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api/react",
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "down") }),
        );
        let (base, task) = spawn_stub(app).await;
        let client = BridgeClient::new(base);

        let err = client
            .react("M1", "g@g.us", "alice@s.whatsapp.net", "X")
            .await
            .unwrap_err();
        assert!(matches!(err, BridgeError::Unreachable(_)));

        task.abort();
    }

    #[tokio::test]
    async fn react_returns_unreachable_on_connection_refused() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);

        let client = BridgeClient::new(format!("http://{addr}"));
        let err = client
            .react("M1", "g@g.us", "alice@s.whatsapp.net", "X")
            .await
            .unwrap_err();
        assert!(matches!(err, BridgeError::Unreachable(_)));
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

    // whatsapp-bridge-stability/06 unit 2: the Radiobox bridge patch adds
    // `reason` to the 503 health body. Real body from the issue.
    async fn health_503_with_body(body: Value) -> HealthReport {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api/health",
            axum::routing::get(move || {
                let body = body.clone();
                async move { (StatusCode::SERVICE_UNAVAILABLE, Json(body)) }
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let report = BridgeClient::new(base).health().await.expect("503 parses");
        task.abort();
        report
    }

    #[tokio::test]
    async fn health_503_parses_bridge_reason() {
        let report = health_503_with_body(json!({
            "connected": false, "status": "disconnected", "reason": "client_outdated"
        }))
        .await;
        assert!(!report.connected);
        assert_eq!(report.reason.as_deref(), Some("client_outdated"));
    }

    #[tokio::test]
    async fn health_503_without_reason_has_none() {
        let report =
            health_503_with_body(json!({ "connected": false, "status": "disconnected" })).await;
        assert_eq!(report.reason, None);
    }

    #[tokio::test]
    async fn send_not_connected_500_is_unreachable() {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api/send",
            post(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"success": false, "message": "Not connected to WhatsApp"})),
                )
            }),
        );
        let (base, task) = spawn_stub(app).await;
        let err = BridgeClient::new(base)
            .send("fam@g.us", "milk")
            .await
            .expect_err("500");
        assert!(
            matches!(err, BridgeError::Unreachable(ref m) if m.contains("Not connected to WhatsApp"))
        );
        task.abort();
    }
}
