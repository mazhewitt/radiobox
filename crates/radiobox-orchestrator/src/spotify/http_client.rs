use reqwest::{Method, StatusCode};
use serde::Deserialize;
use tracing::debug;

use super::types::{DeviceInfo, SpotifyError};
use super::SpotifyClient;

#[derive(Deserialize, Debug)]
struct DevicesResponse {
    devices: Vec<RawDevice>,
}

#[derive(Deserialize, Debug)]
struct RawDevice {
    id: String,
    name: String,
    is_active: bool,
}

pub(super) fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

impl SpotifyClient {
    /// Send an API request, auto-refreshing once on 401.
    pub(super) async fn api_request(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, SpotifyError> {
        let token = self.access_token().await?;
        let url = format!("{}{}", self.api_base, path);
        let resp = self
            .build_request(&method, &url, &token, body.clone())
            .send()
            .await
            .map_err(|e| SpotifyError::Unreachable(format!("{} {}: {}", method, url, e)))?;

        if resp.status() != StatusCode::UNAUTHORIZED {
            return Ok(resp);
        }

        debug!(target: "spotify", "got 401 on {}, refreshing once", path);
        // Force refresh and retry once.
        self.refresh().await?;
        let token = self.access_token().await?;
        self.build_request(&method, &url, &token, body)
            .send()
            .await
            .map_err(|e| SpotifyError::Unreachable(format!("{} {} (retry): {}", method, url, e)))
    }

    fn build_request(
        &self,
        method: &Method,
        url: &str,
        token: &str,
        body: Option<serde_json::Value>,
    ) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .request(method.clone(), url)
            .header("Authorization", format!("Bearer {}", token));
        if let Some(b) = body {
            r = r.header("Content-Type", "application/json").json(&b);
        } else if matches!(*method, Method::PUT | Method::POST) {
            // Spotify's API gateway returns HTTP 411 (Length Required)
            // for PUT/POST without a `Content-Length` header — even when
            // the body is empty (verified on UTM 2026-05-15 with a
            // `/v1/me/player/pause` voice command). reqwest's default
            // doesn't emit Content-Length for body-less requests; set
            // it explicitly so the gateway accepts the call.
            r = r.header("Content-Length", "0");
        }
        r
    }

    /// 3.6 — GET /v1/me/player/devices, filter by name.
    pub async fn lookup_device_by_name(
        &self,
        name: &str,
    ) -> Result<Option<DeviceInfo>, SpotifyError> {
        let resp = self
            .api_request(Method::GET, "/v1/me/player/devices", None)
            .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/me/player/devices HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: DevicesResponse = serde_json::from_str(&text)
            .map_err(|e| SpotifyError::Unreachable(format!("parse devices: {}: {}", e, text)))?;
        Ok(parsed
            .devices
            .into_iter()
            .find(|d| d.name == name)
            .map(|d| DeviceInfo {
                id: d.id,
                is_active: d.is_active,
            }))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header, method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::tests_common::{build_client, write_token};
    use tempfile::TempDir;

    #[tokio::test]
    async fn lookup_device_filters_by_name() {
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
            })))
            .mount(&accounts)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .and(header("authorization", "Bearer AT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [
                    {"id": "phone-id", "name": "iPhone", "is_active": true, "type": "Smartphone"},
                    {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"},
                ]
            })))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let dev = client
            .lookup_device_by_name("Radiobox")
            .await
            .expect("ok")
            .expect("present");
        assert_eq!(dev.id, "kitchen-id");
        assert!(!dev.is_active);

        let missing = client.lookup_device_by_name("Nope").await.expect("ok");
        assert!(missing.is_none());
    }

    #[tokio::test]
    async fn auto_refresh_on_401_retries_request_once() {
        // The retry path the api_request helper guarantees: first call hits
        // 401, second call (after forced refresh) succeeds.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
            })))
            .mount(&accounts)
            .await;

        // First request to /v1/me/player/devices: 401.
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .and(header("authorization", "Bearer AT"))
            .respond_with(ResponseTemplate::new(401))
            .up_to_n_times(1)
            .mount(&api)
            .await;

        // Second request (post-retry): success.
        Mock::given(method("GET"))
            .and(path_regex(r"^/v1/me/player/devices$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": []})))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let devs = client.lookup_device_by_name("Radiobox").await.expect("ok");
        assert!(devs.is_none());
    }

    // --- Reclaim composition (reclaim-kitchen-spotify-speaker) ---------------
    // These exercise the real `ReclaimClient::reclaim_for` poll over the real
    // `lookup_device_by_name`, the exact composition `reclaim_kitchen_device`
    // uses in `skills/spotify/recovery.rs`. The device list flips absent→present to
    // model a takeover that the host reclaim restores (spec scenario
    // "Auto-reclaim restores the device and the retried play starts"), and an
    // always-absent list to model reclaim failing within the timeout (spec
    // scenario "Reclaim does not restore the device within the timeout").

    fn reclaim_client(dir: &TempDir) -> crate::reclaim::ReclaimClient {
        use std::time::Duration;
        crate::reclaim::ReclaimClient::new(crate::reclaim::ReclaimConfig {
            enabled: true,
            sentinel_path: dir.path().join("reclaim/reclaim.request"),
            stamp_path: dir.path().join("reclaim/librespot-restart.stamp"),
            timeout: Duration::from_millis(500),
            poll_interval: Duration::from_millis(10),
            cooldown: Duration::from_millis(10),
        })
    }

    /// Simulate the host oneshot completing its restart: write the completion
    /// stamp (post-signal mtime) after `delay_ms`.
    fn write_restart_stamp_after(dir: &TempDir, delay_ms: u64) {
        let stamp = dir.path().join("reclaim/librespot-restart.stamp");
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
            std::fs::write(&stamp, "1\n").unwrap();
        });
    }

    #[tokio::test]
    async fn reclaim_polls_device_list_until_radiobox_reappears() {
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "RT");
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
            })))
            .mount(&accounts)
            .await;

        // First poll: device absent (taken over). Subsequent polls: the host
        // reclaim has restarted librespot as the kitchen account, so Radiobox
        // is back in the device list.
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": []})))
            .up_to_n_times(1)
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [
                    {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
                ]
            })))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let reclaim = reclaim_client(&dir);
        write_restart_stamp_after(&dir, 20);

        let device = reclaim
            .reclaim_for(|| async {
                client
                    .lookup_device_by_name("Radiobox")
                    .await
                    .ok()
                    .flatten()
            })
            .await;

        assert_eq!(
            device.map(|d| d.id),
            Some("kitchen-id".to_string()),
            "reclaim must return the device once Radiobox re-registers"
        );
        assert!(
            dir.path().join("reclaim/reclaim.request").exists(),
            "reclaim must signal the host trigger via the sentinel"
        );
    }

    #[tokio::test]
    async fn reclaim_returns_none_when_radiobox_never_reappears() {
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "RT");
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
            })))
            .mount(&accounts)
            .await;

        // Device stays absent for the whole reclaim window (e.g. a stale
        // kitchen blob that can't authenticate). The caller falls back to the
        // spoken offline error and issues no play/transfer.
        Mock::given(method("GET"))
            .and(path("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"devices": []})))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let reclaim = reclaim_client(&dir);
        // Restart completes (stamp lands) but the device never re-registers —
        // this exercises the device-absence timeout, not the stamp gate.
        write_restart_stamp_after(&dir, 20);

        let device = reclaim
            .reclaim_for(|| async {
                client
                    .lookup_device_by_name("Radiobox")
                    .await
                    .ok()
                    .flatten()
            })
            .await;

        assert!(
            device.is_none(),
            "reclaim must return None when Radiobox never reappears within the timeout"
        );
    }
}
