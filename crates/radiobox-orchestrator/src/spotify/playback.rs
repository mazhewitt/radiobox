use reqwest::{Method, StatusCode};
use serde::Deserialize;
use tracing::{info, warn};

use super::http_client::urlencode;
use super::types::{ContextKind, DeviceInfo, NowPlaying, SpotifyError};
use super::SpotifyClient;

/// Spotify returns HTTP 403 "Restriction violated" for a player command that is
/// redundant or arrives before a just-(re)started device is ready to accept
/// remote control — e.g. the retried play immediately after a reclaim restart
/// (reclaim-kitchen-spotify-speaker), or a transfer to a device already active
/// on that context. Playback still proceeds on the device, so this is treated
/// as benign rather than mapped to the harsh "Spotify isn't reachable" error.
fn is_benign_restriction(status: StatusCode, body: &str) -> bool {
    status == StatusCode::FORBIDDEN && body.contains("Restriction violated")
}

#[derive(Deserialize, Debug)]
struct CurrentlyPlayingResponse {
    progress_ms: Option<u64>,
    item: Option<CurrentItem>,
}

#[derive(Deserialize, Debug)]
struct CurrentItem {
    name: String,
    duration_ms: Option<u64>,
    artists: Option<Vec<CurrentArtist>>,
    #[serde(default)]
    uri: Option<String>,
}

#[derive(Deserialize, Debug)]
struct CurrentArtist {
    name: String,
}

impl SpotifyClient {
    /// 3.8 — Transfer to `device_id` unconditionally, then start the context.
    /// We always issue `PUT /v1/me/player` with `{ device_ids: [id], play: false }`
    /// regardless of `device.is_active`, because Spotify's `is_active` flag can
    /// drift from reality in a multi-device household (a recently-paused phone can
    /// leave Radiobox reported as active while playback routes elsewhere). See
    /// `.scratch/spotify-select-radiobox-device-on-play-start/` for the source issue.
    ///
    /// We do NOT use `transfer(play: true)` to collapse the two calls:
    /// per Spotify's docs, the `play` flag on `/v1/me/player` restarts
    /// whatever was playing on the previous device — there is no
    /// documented shape that atomically transfers AND starts a new
    /// `context_uri`.
    pub async fn play_context(
        &self,
        context_uri: &str,
        kind: &ContextKind,
        device: &DeviceInfo,
    ) -> Result<(), SpotifyError> {
        let body = serde_json::json!({
            "device_ids": [device.id],
            "play": false,
        });
        let resp = self
            .api_request(Method::PUT, "/v1/me/player", Some(body))
            .await?;
        let status = resp.status();
        if !status.is_success() && status != StatusCode::NO_CONTENT {
            let text = resp.text().await.unwrap_or_default();
            if status == StatusCode::NOT_FOUND {
                return Err(SpotifyError::DeviceNotFound {
                    name: self.device_name.clone(),
                });
            }
            if status.is_server_error() {
                return Err(SpotifyError::TransferFailed {
                    status: status.as_u16(),
                    body: text,
                });
            }
            if is_benign_restriction(status, &text) {
                // Device just (re)registered or is already active on this
                // context — Spotify rejects the transfer but playback proceeds.
                // Don't fail; fall through to the play call.
                warn!(
                    target: "spotify",
                    status = status.as_u16(),
                    "transfer returned 403 Restriction violated — benign (device readiness/redundant), proceeding to play"
                );
            } else {
                return Err(SpotifyError::Rejected {
                    status: status.as_u16(),
                    body: text,
                });
            }
        }
        // Spotify's player API uses `uris=[...]` for single-track
        // playback and `context_uri` for album/playlist/artist
        // contexts. Picking the wrong shape on a `spotify:track:` URI
        // results in HTTP 400.
        let body = match kind {
            ContextKind::Track | ContextKind::Episode => {
                serde_json::json!({ "uris": [context_uri] })
            }
            ContextKind::Album
            | ContextKind::Playlist
            | ContextKind::Artist
            | ContextKind::Show => {
                serde_json::json!({ "context_uri": context_uri })
            }
        };
        let path = format!("/v1/me/player/play?device_id={}", urlencode(&device.id));
        let resp = self.api_request(Method::PUT, &path, Some(body)).await?;
        let status = resp.status();
        if status.is_success() || status == StatusCode::NO_CONTENT {
            self.remember_played_device(device);
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::NOT_FOUND {
            return Err(SpotifyError::DeviceNotFound {
                name: self.device_name.clone(),
            });
        }
        if status.is_server_error() {
            return Err(SpotifyError::PlayFailed {
                status: status.as_u16(),
                body: text,
            });
        }
        if is_benign_restriction(status, &text) {
            // Playback is starting (or already active) on the device even though
            // Spotify rejected the command — music is the ack, so treat as
            // success rather than speaking the unreachable error. This is the
            // readiness race the reclaim retry path hits right after a librespot
            // restart. See reclaim-kitchen-spotify-speaker.
            warn!(
                target: "spotify",
                status = status.as_u16(),
                "play returned 403 Restriction violated — benign (playback proceeds on device), treating as success"
            );
            self.remember_played_device(device);
            return Ok(());
        }
        Err(SpotifyError::Rejected {
            status: status.as_u16(),
            body: text,
        })
    }

    /// 3.9 — PUT /v1/me/player/pause. Stamps the call (before and after) as
    /// the orchestrator's own pause so the librespot `paused` event it causes
    /// is not taken for a user pause (see [`super::autoresume`]).
    pub async fn pause(&self) -> Result<(), SpotifyError> {
        self.pause_at("/v1/me/player/pause").await
    }

    /// The wake-word pause: [`Self::pause`] aimed at the device the last
    /// successful play started on, so a session since moved to a phone is
    /// left alone. With no play remembered (Spotify started from the app, or
    /// the orchestrator restarted) it is the bare pause; it never looks the
    /// device up, which would delay the capture. A stale id fails the pause.
    pub async fn pause_played_device(&self) -> Result<(), SpotifyError> {
        let id = self.played_device_id.lock().unwrap().clone();
        match id {
            Some(id) => {
                let path = format!("/v1/me/player/pause?device_id={}", urlencode(&id));
                self.pause_at(&path).await
            }
            None => self.pause().await,
        }
    }

    async fn pause_at(&self, path: &str) -> Result<(), SpotifyError> {
        self.activity.note_own_pause(std::time::Instant::now());
        let result = self.player_action(path).await;
        self.activity.note_own_pause(std::time::Instant::now());
        result
    }

    fn remember_played_device(&self, device: &DeviceInfo) {
        *self.played_device_id.lock().unwrap() = Some(device.id.clone());
    }

    /// `PUT /v1/me/player {device_ids:[id], play:true}` — hand playback back
    /// to `device` and continue Spotify's current context at its position.
    /// Used by the post-driftwatch auto-resume. A 403 "Restriction violated"
    /// is benign, as for [`Self::play_context`]'s transfer.
    pub async fn transfer_and_play(&self, device: &DeviceInfo) -> Result<(), SpotifyError> {
        let body = serde_json::json!({ "device_ids": [device.id], "play": true });
        let resp = self
            .api_request(Method::PUT, "/v1/me/player", Some(body))
            .await?;
        let status = resp.status();
        if status.is_success() {
            // A 2xx only means Spotify *accepted* the transfer; playback is
            // confirmed separately by the `playing` event. Log the status so the
            // accept/403-benign split is visible (librespot-connect-session-drift/02).
            info!(target: "spotify", status = status.as_u16(), "autoresume transfer accepted");
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::NOT_FOUND {
            return Err(SpotifyError::DeviceNotFound {
                name: self.device_name.clone(),
            });
        }
        if status.is_server_error() {
            return Err(SpotifyError::TransferFailed {
                status: status.as_u16(),
                body: text,
            });
        }
        if is_benign_restriction(status, &text) {
            // A 403 "Restriction violated" on a resume usually means Spotify
            // thinks it is already playing on that session — exactly the state
            // where the device may in fact be paused. Worth a WARN so the next
            // incident doesn't depend on inferring it from response latency.
            warn!(
                target: "spotify",
                status = status.as_u16(),
                "autoresume transfer 403 Restriction violated (benign); playback may proceed on device"
            );
            return Ok(());
        }
        Err(SpotifyError::Rejected {
            status: status.as_u16(),
            body: text,
        })
    }

    /// `PUT /v1/me/player/play?device_id=<id>` with no body — resume Spotify's
    /// current context on `device`, keeping its position. Used as the one retry
    /// when an auto-resume transfer's `playing` event never arrives (the
    /// transfer was accepted but playback did not start; see
    /// `librespot-connect-session-drift/02`). It is a play, not a pause, so it
    /// stamps no own-pause.
    pub async fn resume_on_device(&self, device: &DeviceInfo) -> Result<(), SpotifyError> {
        let path = format!("/v1/me/player/play?device_id={}", urlencode(&device.id));
        self.player_action_no_active_session(&path, Method::PUT)
            .await
    }

    /// Cold-replay a stored context on the configured device. Used by
    /// provider-named resume ("resume Spotify") when a bare `resume()`
    /// returned `NoActiveSession` (the Connect session died). Looks up the
    /// device by name, then starts the context. `NoActiveSession` if the
    /// device is no longer present. See `provider-named-resume` design D2.
    pub async fn replay_context(
        &self,
        context_uri: &str,
        kind: &ContextKind,
    ) -> Result<(), SpotifyError> {
        let device = match self.lookup_device_by_name(&self.device_name).await? {
            Some(d) => d,
            None => return Err(SpotifyError::NoActiveSession),
        };
        self.play_context(context_uri, kind, &device).await
    }

    /// 3.9 — PUT /v1/me/player/play (no body — resumes current context).
    pub async fn resume(&self) -> Result<(), SpotifyError> {
        self.player_action("/v1/me/player/play").await
    }

    async fn player_action(&self, path: &str) -> Result<(), SpotifyError> {
        let resp = self.api_request(Method::PUT, path, None).await?;
        let status = resp.status();
        if status.is_success() || status == StatusCode::NO_CONTENT {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::NOT_FOUND {
            return Err(SpotifyError::DeviceNotFound {
                name: self.device_name.clone(),
            });
        }
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "{} HTTP {}: {}",
                path, status, text
            )));
        }
        Err(SpotifyError::Rejected {
            status: status.as_u16(),
            body: text,
        })
    }

    /// 3.10 — GET /v1/me/player/currently-playing; 204 → Idle.
    pub async fn currently_playing(&self) -> Result<NowPlaying, SpotifyError> {
        let resp = self
            .api_request(Method::GET, "/v1/me/player/currently-playing", None)
            .await?;
        let status = resp.status();
        if status == StatusCode::NO_CONTENT {
            return Ok(NowPlaying::Idle);
        }
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/currently-playing HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: CurrentlyPlayingResponse = serde_json::from_str(&text).map_err(|e| {
            SpotifyError::Unreachable(format!("parse currently-playing: {}: {}", e, text))
        })?;
        let item = match parsed.item {
            Some(item) => item,
            None => return Ok(NowPlaying::Idle),
        };
        let artist = item
            .artists
            .as_ref()
            .and_then(|a| a.first().map(|a| a.name.clone()));
        Ok(NowPlaying::Playing {
            title: item.name,
            artist,
            position_ms: parsed.progress_ms.unwrap_or(0),
            duration_ms: item.duration_ms,
        })
    }

    /// The `uri` of the currently-playing item, or `None` when nothing is
    /// playing (204) or the item has no URI. Passes
    /// `additional_types=episode` so podcast episodes are returned (the
    /// default response only includes track items). Used by the episode
    /// selector's relative-ordinal path to locate the playing cursor in
    /// the fetched page. See `add-spotify-episode-selector` design D3.
    pub async fn currently_playing_uri(&self) -> Result<Option<String>, SpotifyError> {
        let resp = self
            .api_request(
                Method::GET,
                "/v1/me/player/currently-playing?additional_types=episode",
                None,
            )
            .await?;
        let status = resp.status();
        if status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/currently-playing HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: CurrentlyPlayingResponse = serde_json::from_str(&text).map_err(|e| {
            SpotifyError::Unreachable(format!("parse currently-playing: {}: {}", e, text))
        })?;
        Ok(parsed.item.and_then(|i| i.uri))
    }

    /// Look up the configured device name and return its id, or
    /// `NoActiveSession` if the device is not in the device list.
    async fn resolve_device_id(&self) -> Result<String, SpotifyError> {
        match self.lookup_device_by_name(&self.device_name).await? {
            Some(dev) => Ok(dev.id),
            None => Err(SpotifyError::NoActiveSession),
        }
    }

    /// POST /v1/me/player/next — skip to next track. 404 → NoActiveSession.
    pub async fn next(&self) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!("/v1/me/player/next?device_id={}", urlencode(&device_id));
        self.player_action_no_active_session(&path, Method::POST)
            .await
    }

    /// POST /v1/me/player/previous — skip to previous track. 404 → NoActiveSession.
    pub async fn previous(&self) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!("/v1/me/player/previous?device_id={}", urlencode(&device_id));
        self.player_action_no_active_session(&path, Method::POST)
            .await
    }

    /// PUT /v1/me/player/seek?position_ms=0 — seek to beginning of track.
    /// 404 → NoActiveSession.
    pub async fn restart_track(&self) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!(
            "/v1/me/player/seek?position_ms=0&device_id={}",
            urlencode(&device_id)
        );
        self.player_action_no_active_session(&path, Method::PUT)
            .await
    }

    /// PUT /v1/me/player/seek?position_ms=<n>&device_id=<dev> — absolute
    /// seek to a position. Used by `playback_ops::seek_relative` after the
    /// orchestrator reads `currently_playing`, clamps, and computes
    /// `new_ms`. 404 → NoActiveSession.
    pub async fn seek_to_position_ms(&self, position_ms: u32) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!(
            "/v1/me/player/seek?position_ms={}&device_id={}",
            position_ms,
            urlencode(&device_id)
        );
        self.player_action_no_active_session(&path, Method::PUT)
            .await
    }

    /// Like `player_action` but maps 404 → `NoActiveSession` instead of
    /// `DeviceNotFound`. Used for skip/seek/volume commands where a 404
    /// means there is no active playback session (not that the device is
    /// absent from the device list).
    async fn player_action_no_active_session(
        &self,
        path: &str,
        method: Method,
    ) -> Result<(), SpotifyError> {
        let resp = self.api_request(method, path, None).await?;
        let status = resp.status();
        if status.is_success() || status == StatusCode::NO_CONTENT {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::NOT_FOUND {
            return Err(SpotifyError::NoActiveSession);
        }
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "{} HTTP {}: {}",
                path, status, text
            )));
        }
        Err(SpotifyError::Rejected {
            status: status.as_u16(),
            body: text,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::tests_common::{
        build_client, setup_with_device, standard_search_setup, write_token,
    };
    use super::super::{ContextKind, DeviceInfo, NowPlaying, SpotifyError};

    #[tokio::test]
    async fn currently_playing_uri_requests_episode_additional_types_and_returns_uri() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        // The `additional_types=episode` query param is load-bearing: without
        // it Spotify returns only track items, so podcast episodes never
        // surface and the relative-ordinal path always misses. Pin it.
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .and(query_param("additional_types", "episode"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "item": {"uri": "spotify:episode:E4", "name": "Ep 4"}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let uri = client
            .currently_playing_uri()
            .await
            .expect("should succeed");
        assert_eq!(uri.as_deref(), Some("spotify:episode:E4"));
    }

    #[tokio::test]
    async fn currently_playing_uri_204_is_none() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let uri = client
            .currently_playing_uri()
            .await
            .expect("should succeed");
        assert!(uri.is_none());
    }

    #[tokio::test]
    async fn play_context_transfers_when_device_inactive_then_plays() {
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(query_param("device_id", "kitchen-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: false,
        };
        client
            .play_context("spotify:album:ALB1", &ContextKind::Album, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_always_transfers() {
        // Even when is_active == true, the client MUST issue the transfer call
        // (PUT /v1/me/player with play: false) before the play call.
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .and(body_json(
                json!({ "device_ids": ["kitchen-id"], "play": false }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        client
            .play_context("spotify:playlist:PL1", &ContextKind::Playlist, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_routes_to_radiobox_when_phone_is_focused() {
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
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [
                    {"id": "phone-id", "name": "iPhone", "is_active": true, "type": "Smartphone"},
                    {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"},
                ]
            })))
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .and(body_json(
                json!({ "device_ids": ["kitchen-id"], "play": false }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(query_param("device_id", "kitchen-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = client
            .lookup_device_by_name("Radiobox")
            .await
            .expect("lookup ok")
            .expect("Radiobox present");
        assert_eq!(device.id, "kitchen-id");
        assert!(
            !device.is_active,
            "Radiobox should be reported inactive — the phone is focused"
        );
        client
            .play_context("spotify:album:ALB2", &ContextKind::Album, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_track_uses_uris_body() {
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(body_json(json!({"uris": ["spotify:track:RUTH"]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        client
            .play_context("spotify:track:RUTH", &ContextKind::Track, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_album_uses_context_uri_body() {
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(body_json(json!({"context_uri": "spotify:album:ABC"})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        client
            .play_context("spotify:album:ABC", &ContextKind::Album, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_show_uses_context_uri_body() {
        // add-spotify-podcasts spec scenario "Show context URI plays
        // without an episode lookup": Show MUST dispatch via
        // `context_uri`, NOT `uris=[...]`. Spotify Connect handles
        // episode selection server-side; the orchestrator never fetches
        // `/v1/shows/{id}/episodes`.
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(body_json(
                json!({"context_uri": "spotify:show:5L9aXxRO2X3iSJjvgFhEsa"}),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        client
            .play_context(
                "spotify:show:5L9aXxRO2X3iSJjvgFhEsa",
                &ContextKind::Show,
                &device,
            )
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_episode_uses_uris_body() {
        // add-spotify-podcast-latest task 1.3: Episode dispatches via
        // `uris=[...]`, not `context_uri`. Spotify requires this shape
        // for single-episode playback; `context_uri` with an episode URI
        // results in HTTP 400.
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .and(body_json(json!({"uris": ["spotify:episode:EP1"]})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        client
            .play_context("spotify:episode:EP1", &ContextKind::Episode, &device)
            .await
            .expect("play_context");
    }

    #[tokio::test]
    async fn play_context_403_restriction_violated_on_play_is_benign_success() {
        // Field-observed (Pi, 2026-06-13): a play issued right after a reclaim
        // restarted librespot returns 403 "Restriction violated" but playback
        // still starts. Treat it as success, not the harsh unreachable error.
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
        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"status":403,"message":"Player command failed: Restriction violated","reason":"UNKNOWN"}}"#,
            ))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: false,
        };
        client
            .play_context("spotify:album:ALB1", &ContextKind::Album, &device)
            .await
            .expect("403 Restriction violated on play must be benign success");
    }

    #[tokio::test]
    async fn play_context_403_restriction_violated_on_transfer_proceeds_to_play() {
        // A 403 Restriction violated on the transfer must not abort — the play
        // call still runs (and here succeeds).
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
        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"status":403,"message":"Player command failed: Restriction violated"}}"#,
            ))
            .expect(1)
            .mount(&api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: false,
        };
        client
            .play_context("spotify:playlist:PL1", &ContextKind::Playlist, &device)
            .await
            .expect("403 Restriction violated on transfer must proceed to play");
    }

    #[tokio::test]
    async fn play_context_non_restriction_403_still_errors() {
        // Regression guard: only "Restriction violated" 403s are benign. Any
        // other 403 (e.g. a scope/permission failure) must still surface.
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
        Mock::given(method("PUT"))
            .and(path("/v1/me/player"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/play"))
            .respond_with(ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"status":403,"message":"Insufficient client scope"}}"#,
            ))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = DeviceInfo {
            id: "kitchen-id".to_string(),
            is_active: true,
        };
        let err = client
            .play_context("spotify:album:ABC", &ContextKind::Album, &device)
            .await
            .expect_err("a non-restriction 403 must still error");
        assert!(matches!(err, SpotifyError::Rejected { status: 403, .. }));
    }

    #[tokio::test]
    async fn pause_calls_pause_endpoint() {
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

        // Body-less PUTs MUST carry Content-Length: 0 — Spotify's API
        // gateway rejects without it.
        Mock::given(method("PUT"))
            .and(path("/v1/me/player/pause"))
            .and(header("content-length", "0"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.pause().await.expect("pause");
    }

    #[tokio::test]
    async fn pause_404_maps_to_device_not_found() {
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

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/pause"))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_string(r#"{"error":{"status":404,"message":"Device not found"}}"#),
            )
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.pause().await.expect_err("should fail");
        assert!(matches!(err, SpotifyError::DeviceNotFound { .. }));
    }

    #[tokio::test]
    async fn currently_playing_204_is_idle() {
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
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let np = client.currently_playing().await.expect("ok");
        assert_eq!(np, NowPlaying::Idle);
    }

    #[tokio::test]
    async fn currently_playing_maps_track_to_playing() {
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
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "progress_ms": 42000,
                "item": {
                    "name": "Track Name",
                    "duration_ms": 180000,
                    "artists": [{"name": "The Weeknd"}]
                }
            })))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let np = client.currently_playing().await.expect("ok");
        match np {
            NowPlaying::Playing {
                title,
                artist,
                position_ms,
                duration_ms,
            } => {
                assert_eq!(title, "Track Name");
                assert_eq!(artist.as_deref(), Some("The Weeknd"));
                assert_eq!(position_ms, 42000);
                assert_eq!(duration_ms, Some(180000));
            }
            other => panic!("expected Playing, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn next_posts_to_next_endpoint_with_device_id() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .and(query_param("device_id", "kitchen-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.next().await.expect("next");
    }

    #[tokio::test]
    async fn next_404_maps_to_no_active_session() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/next"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.next().await.expect_err("should fail");
        assert!(matches!(err, SpotifyError::NoActiveSession));
    }

    // spec: spotify-playback/previous-succeeds-against-a-live-spotify-session
    #[tokio::test]
    async fn previous_posts_to_previous_endpoint_with_device_id() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/previous"))
            .and(query_param("device_id", "kitchen-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.previous().await.expect("previous");
    }

    #[tokio::test]
    async fn previous_404_maps_to_no_active_session() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("POST"))
            .and(path("/v1/me/player/previous"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.previous().await.expect_err("should fail");
        assert!(matches!(err, SpotifyError::NoActiveSession));
    }

    #[tokio::test]
    async fn restart_track_puts_seek_to_position_zero() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .and(query_param("position_ms", "0"))
            .and(query_param("device_id", "kitchen-id"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        client.restart_track().await.expect("restart_track");
    }

    #[tokio::test]
    async fn restart_track_404_maps_to_no_active_session() {
        let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client.restart_track().await.expect_err("should fail");
        assert!(matches!(err, SpotifyError::NoActiveSession));
    }
}

#[cfg(test)]
#[path = "playback_routing_order_tests.rs"]
mod routing_order_tests;
