use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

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

impl SpotifyClient {
    /// Returns `Some(reason)` if the client is degraded and can't serve
    /// requests; `None` if it has at least loaded a refresh_token.
    pub async fn is_degraded(&self) -> Option<String> {
        let g = self.inner.lock().await;
        g.degraded_reason.clone()
    }

    /// Force a refresh now. Writes the rotated refresh_token (if any) back
    /// to disk. On success the in-memory access_token is updated.
    pub async fn refresh(&self) -> Result<(), SpotifyError> {
        let mut guard = self.inner.lock().await;
        self.do_refresh(&mut guard).await
    }

    pub(super) async fn do_refresh(&self, guard: &mut Inner) -> Result<(), SpotifyError> {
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

        if !status.is_success() {
            // 4xx — refresh_token revoked / rotated-and-not-persisted /
            // client_id wrong. We can never recover from this without
            // re-running `make spotify-auth`, so flip to degraded so the
            // skill maps to a spoken error.
            let reason = format!("refresh HTTP {}: {}", status, body);
            warn!(target: "spotify", "{}", reason);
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
                if let Err(e) = atomic_write_token(&self.token_path, &updated) {
                    // Disk failure is a real problem — log and degrade.
                    let reason = format!("persist rotated refresh_token: {}", e);
                    warn!(target: "spotify", "{}", reason);
                    guard.degraded_reason = Some(reason.clone());
                    return Err(SpotifyError::Degraded { reason });
                }
                guard.persisted = Some(updated);
                debug!(target: "spotify", "rotated refresh_token persisted");
            }
        }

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
    use wiremock::matchers::{method, path};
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
}
