use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::types::SpotifyError;
use super::{Inner, SpotifyClient, REFRESH_LEEWAY};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub(super) struct PersistedToken {
    pub(super) refresh_token: String,
    pub(super) client_id: String,
    pub(super) obtained_at: u64,
    pub(super) scopes: String,
}

#[derive(Deserialize, Debug)]
struct RefreshResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    scope: Option<String>,
}

pub(super) fn read_token(path: &Path) -> Result<PersistedToken, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
    serde_json::from_str(&raw).map_err(|e| format!("parse {}: {}", path.display(), e))
}

fn atomic_write_token(path: &Path, tok: &PersistedToken) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".spotify-token.{}.tmp",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        let json = serde_json::to_vec_pretty(tok).map_err(std::io::Error::other)?;
        f.write_all(&json)?;
        f.sync_all()?;
        let mut perms = f.metadata()?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(&tmp, perms)?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Token-endpoint attempts per refresh when Spotify answers 5xx. A 5xx
/// never consumed the refresh_token, so resending it is safe; the budget
/// rides out an intermittently-failing accounts endpoint (2026-09-29: ~50%
/// of requests 503'd) without making a voice turn wait long.
pub(super) const REFRESH_5XX_ATTEMPTS: usize = 3;
const REFRESH_5XX_BACKOFF: Duration = Duration::from_millis(300);

/// How many times to retry persisting a rotated refresh_token before degrading.
/// The first attempt usually succeeds; retries cover transient I/O blips
/// (EINTR / brief ENOSPC). Once Spotify has rotated the family server-side we
/// MUST land the new token on disk or the box is dead until a manual re-mint.
const PERSIST_RETRIES: usize = 3;

/// Atomic-write a rotated token, retrying a few times on I/O failure before
/// giving up. Bounded so a permanently-unwritable dir still degrades promptly.
fn write_token_with_retry(path: &Path, tok: &PersistedToken) -> std::io::Result<()> {
    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..PERSIST_RETRIES {
        match atomic_write_token(path, tok) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if attempt + 1 < PERSIST_RETRIES {
                    std::thread::sleep(Duration::from_millis(50 * (attempt as u64 + 1)));
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("persist failed")))
}

/// Append a timestamped JSONL line to a durable token-event log alongside the
/// token file (the dir is bind-mounted into the orchestrator container, so it
/// survives restarts). Best-effort: a failure to record must never break a
/// refresh, so errors are logged and swallowed. This is the audit trail that
/// makes a future external revocation diagnosable (the journal retains ~1h and
/// rotation is otherwise silent — see `.scratch/spotify-refresh-token-revoked/`).
fn append_token_event(token_path: &Path, mut event: serde_json::Value) {
    let dir = token_path.parent().unwrap_or_else(|| Path::new("."));
    let events_path = dir.join("token-events.jsonl");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(obj) = event.as_object_mut() {
        obj.insert("ts".to_string(), serde_json::json!(now));
    }
    let rendered = match serde_json::to_string(&event) {
        Ok(s) => s,
        Err(_) => return,
    };
    match fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&events_path)
    {
        Ok(mut f) => {
            let _ = writeln!(f, "{}", rendered);
        }
        Err(e) => warn!(target: "spotify", "token-event log append failed: {}", e),
    }
}

impl SpotifyClient {
    /// Returns `Some(reason)` if the client is degraded and can't serve
    /// requests; `None` if it has at least loaded a refresh_token.
    pub async fn is_degraded(&self) -> Option<String> {
        let g = self.inner.lock().await;
        g.degraded_reason.clone()
    }

    /// One-lock snapshot for /health: (refresh token loaded, degraded reason).
    /// Pure in-memory read — no network I/O.
    pub async fn health_snapshot(&self) -> (bool, Option<String>) {
        let g = self.inner.lock().await;
        (g.persisted.is_some(), g.degraded_reason.clone())
    }

    /// Force a refresh now. Writes the rotated refresh_token (if any) back
    /// to disk. On success the in-memory access_token is updated.
    pub async fn refresh(&self) -> Result<(), SpotifyError> {
        let mut guard = self.inner.lock().await;
        self.do_refresh(&mut guard).await
    }

    pub(super) async fn do_refresh(&self, guard: &mut Inner) -> Result<(), SpotifyError> {
        let first = self.refresh_attempt(guard).await;
        let Err(SpotifyError::Degraded { .. }) = &first else {
            return first;
        };
        // Self-heal: a fresh token may have been delivered to disk (scp /
        // `make spotify-auth --pi-host`) since the in-memory one was loaded.
        // Reload and retry ONCE — the gate below only opens when the on-disk
        // refresh_token differs from the one we just tried, so a genuinely
        // revoked family can't loop refresh attempts.
        if !self.reload_token_from_disk(guard) {
            return first;
        }
        self.refresh_attempt(guard).await
    }

    /// If the on-disk token file holds a different refresh_token than the
    /// in-memory copy, swap it in and record an audit event. Returns whether
    /// a reload happened.
    fn reload_token_from_disk(&self, guard: &mut Inner) -> bool {
        let disk = match read_token(&self.token_path) {
            Ok(tok) => tok,
            Err(_) => return false,
        };
        let same = guard
            .persisted
            .as_ref()
            .is_some_and(|p| p.refresh_token == disk.refresh_token);
        if same {
            return false;
        }
        info!(target: "spotify", "reloaded newer token from disk; retrying refresh");
        append_token_event(
            &self.token_path,
            serde_json::json!({"event": "reloaded_from_disk", "obtained_at": disk.obtained_at}),
        );
        guard.persisted = Some(disk);
        true
    }

    async fn refresh_attempt(&self, guard: &mut Inner) -> Result<(), SpotifyError> {
        let persisted = guard
            .persisted
            .clone()
            .ok_or_else(|| SpotifyError::Degraded {
                reason: guard
                    .degraded_reason
                    .clone()
                    .unwrap_or_else(|| "no refresh token loaded".to_string()),
            })?;

        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", persisted.refresh_token.as_str()),
            ("client_id", persisted.client_id.as_str()),
        ];

        let url = format!("{}/api/token", self.accounts_base);
        let mut attempt = 1;
        let (status, body) = loop {
            let resp = self
                .http
                .post(&url)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .form(&form)
                .send()
                .await
                .map_err(|e| SpotifyError::Unreachable(format!("POST {}: {}", url, e)))?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_server_error() || attempt >= REFRESH_5XX_ATTEMPTS {
                break (status, body);
            }
            warn!(target: "spotify", "refresh HTTP {} (attempt {}); retrying", status, attempt);
            attempt += 1;
            tokio::time::sleep(REFRESH_5XX_BACKOFF).await;
        };

        if status.is_server_error() {
            // 5xx (e.g. `503 temporarily_unavailable`) is Spotify's outage, not
            // a verdict on the token family — audit it, but leave degraded
            // state alone so the next turn simply retries the refresh.
            let reason = format!("refresh HTTP {}: {}", status, body);
            warn!(target: "spotify", "{}", reason);
            append_token_event(
                &self.token_path,
                serde_json::json!({
                    "event": "refresh_unavailable",
                    "status": status.as_u16(),
                    "detail": body.chars().take(200).collect::<String>(),
                }),
            );
            return Err(SpotifyError::Unreachable(reason));
        }

        if !status.is_success() {
            // 4xx — refresh_token revoked / rotated-and-not-persisted /
            // client_id wrong. We can never recover from this without
            // re-running `make spotify-auth`, so flip to degraded so the
            // skill maps to a spoken error.
            let reason = format!("refresh HTTP {}: {}", status, body);
            warn!(target: "spotify", "{}", reason);
            append_token_event(
                &self.token_path,
                serde_json::json!({
                    "event": "revoked",
                    "status": status.as_u16(),
                    "detail": body.chars().take(200).collect::<String>(),
                }),
            );
            guard.degraded_reason = Some(reason.clone());
            return Err(SpotifyError::Degraded { reason });
        }

        let parsed: RefreshResponse = serde_json::from_str(&body).map_err(|e| {
            SpotifyError::Unreachable(format!("parse token resp: {}: body={}", e, body))
        })?;

        guard.access_token = Some(parsed.access_token.clone());
        guard.access_expires_at =
            Some(Instant::now() + Duration::from_secs(parsed.expires_in.max(1)));

        if let Some(new_rt) = parsed.refresh_token {
            if new_rt != persisted.refresh_token {
                let mut updated = persisted.clone();
                updated.refresh_token = new_rt;
                updated.obtained_at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(updated.obtained_at);
                if let Some(scope) = parsed.scope.as_deref() {
                    updated.scopes = scope.to_string();
                }
                if let Err(e) = write_token_with_retry(&self.token_path, &updated) {
                    // Disk failure after the server already rotated the family is a
                    // real problem (box is dead until re-mint) — record, log, degrade.
                    let reason = format!("persist rotated refresh_token (after retries): {}", e);
                    warn!(target: "spotify", "{}", reason);
                    append_token_event(
                        &self.token_path,
                        serde_json::json!({"event": "persist_failed", "error": e.to_string()}),
                    );
                    guard.degraded_reason = Some(reason.clone());
                    return Err(SpotifyError::Degraded { reason });
                }
                let new_obtained = updated.obtained_at;
                guard.persisted = Some(updated);
                info!(target: "spotify", "rotated refresh_token persisted");
                append_token_event(
                    &self.token_path,
                    serde_json::json!({"event": "rotated", "obtained_at": new_obtained}),
                );
            }
        }

        // A successful refresh proves the loaded token family is live — clear
        // any sticky degraded state (e.g. healed via reload_token_from_disk).
        guard.degraded_reason = None;

        Ok(())
    }

    /// Returns a usable access_token, refreshing if absent or within
    /// `REFRESH_LEEWAY` of expiry. Holds the lock for the duration so
    /// concurrent callers can't race two refreshes in parallel (3.3).
    pub(super) async fn access_token(&self) -> Result<String, SpotifyError> {
        let mut guard = self.inner.lock().await;
        let needs_refresh = match (&guard.access_token, &guard.access_expires_at) {
            (Some(_), Some(deadline)) => *deadline < Instant::now() + REFRESH_LEEWAY,
            _ => true,
        };
        if needs_refresh {
            self.do_refresh(&mut guard).await?;
        }
        guard
            .access_token
            .clone()
            .ok_or_else(|| SpotifyError::Degraded {
                reason: "no access token after refresh".to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::tests_common::{build_client, write_token};
    use super::super::{SpotifyClient, SpotifyError};
    use super::PersistedToken;

    #[tokio::test]
    async fn missing_token_file_is_degraded() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist.json");
        let client = SpotifyClient::from_token_file(missing);
        let reason = client.is_degraded().await.expect("should be degraded");
        assert!(reason.contains("does-not-exist"), "reason: {}", reason);
    }

    #[tokio::test]
    async fn malformed_token_file_is_degraded() {
        let dir = TempDir::new().unwrap();
        let p = dir.path().join("spotify-token.json");
        fs::write(&p, "not json {").unwrap();
        let client = SpotifyClient::from_token_file(p);
        let reason = client.is_degraded().await.expect("should be degraded");
        assert!(reason.contains("parse"), "reason: {}", reason);
    }

    #[tokio::test]
    async fn refresh_persists_rotated_refresh_token() {
        // Live test of D3 + the bootstrap smoke finding: Spotify rotates the
        // refresh_token, we must atomic-rewrite it or the next refresh dies.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "OLD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT1",
                "refresh_token": "ROTATED_RT",
                "expires_in": 3600,
                "scope": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.refresh().await.expect("refresh");

        let raw = fs::read_to_string(&token_path).unwrap();
        let persisted: PersistedToken = serde_json::from_str(&raw).unwrap();
        assert_eq!(persisted.refresh_token, "ROTATED_RT");
    }

    #[tokio::test]
    async fn refresh_4xx_flips_client_to_degraded() {
        // A revoked refresh_token (e.g. previous rotation we failed to
        // persist) should put us in Degraded so the skill speaks the right
        // error instead of looping refresh attempts.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "DEAD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#,
            ))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.refresh().await.expect_err("should fail");
        assert!(matches!(err, SpotifyError::Degraded { .. }));
        assert!(client.is_degraded().await.is_some());
    }

    #[tokio::test]
    async fn refresh_5xx_is_transient_not_degraded() {
        // 2026-09-29 prod: one `503 temporarily_unavailable` from the accounts
        // endpoint was logged as "revoked" and flipped the client to
        // spotify_unauthorised. A 5xx says nothing about the token family —
        // it must surface as Unreachable, leave degraded state alone, and the
        // next refresh must go through.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "LIVE_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(503).set_body_string(
                r#"{"error":"temporarily_unavailable","error_description":""}"#,
            ))
            .up_to_n_times(super::REFRESH_5XX_ATTEMPTS as u64)
            .mount(&accounts)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT1",
                "refresh_token": "ROTATED_RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.refresh().await.expect_err("503 should fail");
        assert!(
            matches!(err, SpotifyError::Unreachable(_)),
            "5xx must be Unreachable, got {:?}",
            err
        );
        assert!(
            client.is_degraded().await.is_none(),
            "5xx must not flip the client to degraded"
        );

        let events = fs::read_to_string(dir.path().join("token-events.jsonl"))
            .expect("a transient failure should still be audited");
        assert!(
            !events.contains("\"event\":\"revoked\""),
            "5xx must not be recorded as a revocation: {}",
            events
        );
        assert!(
            events.contains("\"event\":\"refresh_unavailable\"") && events.contains("503"),
            "expected a refresh_unavailable event with the status: {}",
            events
        );

        client.refresh().await.expect("next refresh succeeds");
        let persisted: PersistedToken =
            serde_json::from_str(&fs::read_to_string(&token_path).unwrap()).unwrap();
        assert_eq!(persisted.refresh_token, "ROTATED_RT");
    }

    #[tokio::test]
    async fn refresh_retries_intermittent_5xx_within_one_call() {
        // 2026-09-29 outage: accounts.spotify.com 503'd ~half of all requests.
        // A flaky-but-up endpoint must not cost the user their turn — retry
        // the 5xx inside the same refresh and succeed.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "LIVE_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(503).set_body_string(
                r#"{"error":"temporarily_unavailable","error_description":""}"#,
            ))
            .up_to_n_times(super::REFRESH_5XX_ATTEMPTS as u64 - 1)
            .mount(&accounts)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT1",
                "refresh_token": "ROTATED_RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.refresh().await.expect("retried refresh succeeds");
        assert!(client.is_degraded().await.is_none());
        let persisted: PersistedToken =
            serde_json::from_str(&fs::read_to_string(&token_path).unwrap()).unwrap();
        assert_eq!(persisted.refresh_token, "ROTATED_RT");
    }

    #[tokio::test]
    async fn rotation_appends_durable_token_event() {
        // A successful rotation must leave an audit line so a later revocation is
        // diagnosable (the journal retains ~1h and rotation is otherwise silent).
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "OLD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT1",
                "refresh_token": "ROTATED_RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.refresh().await.expect("refresh");

        let events = fs::read_to_string(dir.path().join("token-events.jsonl"))
            .expect("token-events.jsonl should exist after a rotation");
        assert!(
            events.contains("\"event\":\"rotated\""),
            "expected a rotated event, got: {}",
            events
        );
        assert!(events.contains("\"ts\":"), "event must carry a timestamp");
    }

    #[tokio::test]
    async fn revocation_appends_durable_token_event() {
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "DEAD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#,
            ))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let _ = client.refresh().await.expect_err("should fail");

        let events = fs::read_to_string(dir.path().join("token-events.jsonl"))
            .expect("token-events.jsonl should exist after a revocation");
        assert!(
            events.contains("\"event\":\"revoked\""),
            "expected a revoked event, got: {}",
            events
        );
        assert!(
            events.contains("400"),
            "revoked event must record the status"
        );
    }

    #[tokio::test]
    async fn refresh_4xx_reloads_newer_disk_token_and_recovers() {
        // Self-heal (spotify-refresh-token-revoked/03 fix c): a fresh token
        // scp'd onto the box must be picked up without an orchestrator
        // restart. The in-memory token 400s, but a different token sits on
        // disk — reload it and retry once instead of flipping degraded.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "OLD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .and(body_string_contains("OLD_RT"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#,
            ))
            .mount(&accounts)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .and(body_string_contains("NEW_RT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT_NEW",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        // A newer token is delivered to disk after the client loaded OLD_RT.
        write_token(&dir, "NEW_RT");

        client
            .refresh()
            .await
            .expect("reload from disk should heal");
        assert!(
            client.is_degraded().await.is_none(),
            "degraded must clear after a successful reloaded refresh"
        );

        let events = fs::read_to_string(dir.path().join("token-events.jsonl")).unwrap();
        assert!(
            events.contains("\"event\":\"reloaded_from_disk\""),
            "self-heal must leave an audit event, got: {}",
            events
        );
    }

    #[tokio::test]
    async fn boot_degraded_client_recovers_when_token_delivered_to_disk() {
        // A box that booted with no/broken token file must heal when a token
        // is delivered later — no restart required.
        let dir = TempDir::new().unwrap();
        let token_path = dir.path().join("spotify-token.json");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        assert!(client.is_degraded().await.is_some(), "degraded at boot");

        write_token(&dir, "DELIVERED_RT");
        client.refresh().await.expect("delivered token should heal");
        assert!(client.is_degraded().await.is_none());
    }

    #[tokio::test]
    async fn refresh_4xx_with_same_disk_token_stays_degraded() {
        // No newer token on disk → the reload path must NOT loop refresh
        // attempts; one retry gate only fires when disk actually differs.
        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "DEAD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":"invalid_grant","error_description":"Refresh token revoked"}"#,
            ))
            .expect(1) // exactly one attempt — no reload retry, no loop
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.refresh().await.expect_err("should stay degraded");
        assert!(matches!(err, SpotifyError::Degraded { .. }));
        assert!(client.is_degraded().await.is_some());
    }

    #[tokio::test]
    async fn persist_failure_after_retries_degrades() {
        // If the rotated token can't be written to disk (here: a read-only dir),
        // the client must degrade rather than silently keep the dead old token —
        // the server has already rotated the family.
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let token_path = write_token(&dir, "OLD_RT");

        let accounts = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT1",
                "refresh_token": "ROTATED_RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&accounts)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;

        // Make the token dir unwritable so the atomic rotated-token write fails
        // on every retry.
        let mut perms = fs::metadata(dir.path()).unwrap().permissions();
        perms.set_mode(0o500);
        fs::set_permissions(dir.path(), perms).unwrap();

        let err = client.refresh().await.expect_err("persist must fail");
        assert!(matches!(err, SpotifyError::Degraded { .. }));
        assert!(client.is_degraded().await.is_some());

        // Restore perms so TempDir cleanup succeeds.
        let mut perms = fs::metadata(dir.path()).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(dir.path(), perms).unwrap();
    }
}

#[cfg(test)]
#[path = "token_rotation_persist_tests.rs"]
mod rotation_persist_tests;
