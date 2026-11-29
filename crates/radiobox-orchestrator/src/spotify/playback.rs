use std::time::{Duration, Instant};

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
/// on that context. Playback usually still proceeds on the device, so on a
/// transfer it is not mapped to the harsh "Spotify isn't reachable" error. On
/// the play step it is not proof either way: librespot also answers it when it
/// could not load what was asked (Pi, 2026-11-23), so `play_context` counts it
/// as a success only once librespot reports `playing`.
fn is_benign_restriction(status: StatusCode, body: &str) -> bool {
    status == StatusCode::FORBIDDEN && body.contains("Restriction violated")
}

/// How often a refused play re-checks for librespot's `playing` event.
const PLAY_CONFIRM_POLL: Duration = Duration::from_millis(50);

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
        self.play_with_context_fallback(context_uri, kind, device, None)
            .await
    }

    /// [`Self::play_context`], plus one fallback for a single-item play:
    /// when a track's or episode's `uris` play is answered 403 "Restriction
    /// violated" and its album (track) or show (episode) is known, it is
    /// retried at once — without waiting the confirmation window — as that
    /// context starting at the item
    /// (`.scratch/spotify-track-play-refused-silent/01` and `/02`: librespot
    /// 0.8.0 stopped starting single-item plays on 2026-11-23, contexts still
    /// start). The retry's answer is judged by the same rules as any play.
    /// No other kind, and no other failure, is retried.
    pub async fn play_with_context_fallback(
        &self,
        context_uri: &str,
        kind: &ContextKind,
        device: &DeviceInfo,
        fallback_context_uri: Option<&str>,
    ) -> Result<(), SpotifyError> {
        // Baseline for confirming a refused play (below). Taken before the
        // transfer so a `playing` that beats either response counts, and one
        // from an earlier session cannot.
        let started_at = Instant::now();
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
        let fallback = match kind {
            ContextKind::Track => {
                fallback_context_uri.map(|uri| (uri, ContextKind::Album, "track", "album"))
            }
            ContextKind::Episode => {
                fallback_context_uri.map(|uri| (uri, ContextKind::Show, "episode", "show"))
            }
            _ => None,
        };
        let resp = match fallback {
            Some((fallback_uri, fallback_kind, item, context))
                if resp.status() == StatusCode::FORBIDDEN =>
            {
                let text = resp.text().await.unwrap_or_default();
                if !is_benign_restriction(StatusCode::FORBIDDEN, &text) {
                    return Err(SpotifyError::Rejected {
                        status: StatusCode::FORBIDDEN.as_u16(),
                        body: text,
                    });
                }
                warn!(
                    target: "spotify",
                    status = 403u16,
                    uri = context_uri,
                    fallback_uri,
                    body = %text,
                    "{item} play returned 403 Restriction violated — retrying at once as its {context} with the {item} as the offset"
                );
                let body = serde_json::json!({
                    "context_uri": fallback_uri,
                    "offset": { "uri": context_uri },
                });
                let resp = self.api_request(Method::PUT, &path, Some(body)).await?;
                let result = self
                    .judge_play(resp, started_at, &fallback_kind, fallback_uri, device)
                    .await;
                match &result {
                    Ok(()) => {
                        info!(target: "spotify", uri = context_uri, fallback_uri, "{item} play fallback to {context} context started")
                    }
                    Err(err) => {
                        info!(target: "spotify", uri = context_uri, fallback_uri, error = %err, "{item} play fallback to {context} context failed")
                    }
                }
                return result;
            }
            _ => resp,
        };
        self.judge_play(resp, started_at, kind, context_uri, device)
            .await
    }

    /// The answer to a play step (`PUT /v1/me/player/play`): 2xx is started;
    /// 404, 5xx and other refusals are errors; a 403 "Restriction violated"
    /// is started only once librespot reports `playing` at or after
    /// `started_at`, within the confirmation window.
    async fn judge_play(
        &self,
        resp: reqwest::Response,
        started_at: Instant,
        kind: &ContextKind,
        context_uri: &str,
        device: &DeviceInfo,
    ) -> Result<(), SpotifyError> {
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
            // Spotify refused the command, yet playback may be starting anyway
            // — the readiness race the reclaim retry hits right after a
            // librespot restart (reclaim-kitchen-spotify-speaker). The same
            // 403 is what comes back when librespot failed to load the item,
            // so the refusal settles nothing: librespot's `playing` event does.
            if self.playing_confirmed_since(started_at).await {
                warn!(
                    target: "spotify",
                    status = status.as_u16(),
                    kind = kind.as_str(),
                    "play returned 403 Restriction violated but librespot reports playing — treating as success"
                );
                self.remember_played_device(device);
                return Ok(());
            }
            warn!(
                target: "spotify",
                status = status.as_u16(),
                kind = kind.as_str(),
                uri = context_uri,
                confirm_timeout_ms = self.play_confirm_timeout.as_millis() as u64,
                "play returned 403 Restriction violated and librespot never reported playing — nothing started"
            );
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

    /// Wait up to `play_confirm_timeout` for a librespot `playing` event at or
    /// after `since`.
    async fn playing_confirmed_since(&self, since: Instant) -> bool {
        let deadline = Instant::now() + self.play_confirm_timeout;
        loop {
            if self.activity.playing_since(since) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(PLAY_CONFIRM_POLL).await;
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
#[path = "playback_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "playback_routing_order_tests.rs"]
mod routing_order_tests;

#[cfg(test)]
#[path = "playback_track_fallback_tests.rs"]
mod track_fallback_tests;

#[cfg(test)]
#[path = "playback_episode_fallback_tests.rs"]
mod episode_fallback_tests;
