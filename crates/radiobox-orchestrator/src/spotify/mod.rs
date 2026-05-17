//! Spotify Web API client + provider state.
//!
//! Owns the refresh_token, gates concurrent refresh behind a Mutex, and
//! exposes the small surface the SpotifySkill / playback_control / now_playing
//! handlers need: device lookup by name, album+playlist search, play_context,
//! pause / resume, currently_playing.
//!
//! Token lifecycle (D3 + the live test that confirmed Spotify rotates eagerly):
//! every refresh inspects the response for a new `refresh_token` and
//! atomic-rewrites the on-disk JSON if Spotify rotated. Skipping that write
//! makes the next refresh return HTTP 400 (verified on the bootstrap smoke).

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;
use tracing::{debug, warn};

const ACCOUNTS_DEFAULT: &str = "https://accounts.spotify.com";
const API_DEFAULT: &str = "https://api.spotify.com";
const REFRESH_LEEWAY: Duration = Duration::from_secs(5 * 60);

/// Which content provider the orchestrator is currently treating as
/// "playing". Read by `playback_control` and `now_playing` to route the
/// request to the right backend. See `design.md` D1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Bbc,
    Spotify,
}

#[derive(Debug, Error)]
pub enum SpotifyError {
    /// Token file missing/unreadable, or refresh failed at boot.
    /// Skill maps to "Sorry, Spotify isn't authorised right now."
    #[error("spotify degraded: {reason}")]
    Degraded { reason: String },

    /// Search returned no albums or playlists.
    #[error("spotify search returned no results for {query:?}")]
    NoResults { query: String },

    /// `/v1/me/player/devices` did not contain the named device, or a
    /// player call returned 404 (no active device).
    #[error("spotify device {name:?} not found")]
    DeviceNotFound { name: String },

    /// 5xx, transport error, timeout.
    #[error("spotify unreachable: {0}")]
    Unreachable(String),

    /// Caller-provided input was invalid (e.g. empty query).
    #[error("validation: {0}")]
    Validation(String),

    /// 4xx that wasn't 401 (e.g. malformed body, 403 scope issue).
    #[error("spotify rejected request: HTTP {status} — {body}")]
    Rejected { status: u16, body: String },

    /// Player endpoint returned 404 — no active device / no active session.
    /// Distinct from `DeviceNotFound` (device list lookup); this covers
    /// commands sent to a device that exists in the list but has no active
    /// session (e.g. next/previous when nothing is queued).
    #[error("spotify: no active playback session")]
    NoActiveSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextKind {
    Album,
    Playlist,
    /// `spotify:artist:<id>` context — plays the artist's top tracks
    /// in Spotify's popularity order. Returned by the
    /// `SearchOutcome::Artist` exact-match shortcut.
    Artist,
    /// `spotify:track:<id>` — single-track playback via `uris=[...]`
    /// on `PUT /v1/me/player/play` (not `context_uri`).
    Track,
}

impl ContextKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContextKind::Album => "album",
            ContextKind::Playlist => "playlist",
            ContextKind::Artist => "artist",
            ContextKind::Track => "track",
        }
    }
}

/// Structured-field search input. The scoped LLM populates whichever
/// fields it can extract; the search builder serialises filled fields
/// into Spotify's `q=field:"value"` syntax and picks `type=` to match
/// the dominant field. Missing-all-fields is the freeform-fallback
/// case — caller passes only `query`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuredQuery {
    pub track: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub playlist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    /// Freeform fallback. Used when no structured fields are set, OR
    /// as the human-readable label in error messages.
    pub query: Option<String>,
}

impl StructuredQuery {
    /// True when no field carries content (all `None` or empty).
    pub fn is_empty(&self) -> bool {
        let any = [
            self.track.as_deref(),
            self.album.as_deref(),
            self.artist.as_deref(),
            self.playlist.as_deref(),
            self.genre.as_deref(),
            self.year.as_deref(),
            self.query.as_deref(),
        ]
        .iter()
        .any(|f| f.map(|s| !s.trim().is_empty()).unwrap_or(false));
        !any
    }

    /// Convenience constructor for the freeform-only path (callers
    /// that haven't migrated to structured fields).
    pub fn from_query(q: impl Into<String>) -> Self {
        Self {
            query: Some(q.into()),
            ..Self::default()
        }
    }

    /// Human-readable label for error messages ("I couldn't find …").
    /// Prefer the most specific structured field; fall back to `query`.
    pub fn display_label(&self) -> String {
        for (a, b) in [
            (self.track.as_deref(), self.artist.as_deref()),
            (self.album.as_deref(), self.artist.as_deref()),
        ] {
            if let (Some(x), Some(y)) = (
                a.map(str::trim).filter(|s| !s.is_empty()),
                b.map(str::trim).filter(|s| !s.is_empty()),
            ) {
                return format!("{x} by {y}");
            }
        }
        for f in [
            self.track.as_deref(),
            self.album.as_deref(),
            self.playlist.as_deref(),
            self.artist.as_deref(),
            self.genre.as_deref(),
            self.year.as_deref(),
            self.query.as_deref(),
        ] {
            if let Some(s) = f.map(str::trim).filter(|s| !s.is_empty()) {
                return s.to_string();
            }
        }
        String::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub uri: String,
    pub name: String,
    pub kind: ContextKind,
}

/// Pure-heuristic search result. Spotify's relevance ranking is the
/// source of truth; we just pick the right kind based on three
/// signals visible in the response:
///
/// 1. Top artist's name normalises to match the query → artist
///    context (`spotify:artist:<id>` — plays top tracks).
/// 2. Top playlist is owned by Spotify (`owner.id == "spotify"`,
///    i.e. an official curated playlist like Release Radar / Daily
///    Mix / This is X) → that playlist.
/// 3. Top album exists → that album (Spotify's relevance order on
///    albums is reliable for album-shaped queries; "park life"
///    returns Blur's Parklife at the top).
/// 4. Fallback: top playlist regardless of owner.
/// 5. Nothing → `Empty`.
///
/// No LLM rerank: Spotify's own ranking + the owner signal does the
/// disambiguation. Verified empirically 2026-05-15 on UTM — the
/// LLM-rerank approach struggled because the LLM didn't see artist
/// or owner metadata in the prompt; these heuristics use that
/// metadata directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    /// A definitive pick was made from the search response.
    Pick(SearchResult),
    /// Spotify returned nothing for the query.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NowPlaying {
    Idle,
    Playing {
        title: String,
        artist: Option<String>,
        position_ms: u64,
        duration_ms: Option<u64>,
    },
}

/// Playback state returned by `GET /v1/me/player`.
/// Used by the orchestrator's volume read-modify-write (task 8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackState {
    pub volume_percent: u8,
    pub is_playing: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct PersistedToken {
    refresh_token: String,
    client_id: String,
    obtained_at: u64,
    scopes: String,
}

#[derive(Debug)]
struct Inner {
    /// `None` once we've entered the degraded path; otherwise the latest
    /// on-disk persistent state.
    persisted: Option<PersistedToken>,
    /// Reason recorded when we slipped into degraded state, surfaced to
    /// the skill so it can map to a spoken error.
    degraded_reason: Option<String>,
    /// In-memory access token. `None` until first successful refresh.
    access_token: Option<String>,
    /// Monotonic deadline after which we treat the access token as stale.
    access_expires_at: Option<Instant>,
}

pub struct SpotifyClient {
    inner: Arc<Mutex<Inner>>,
    token_path: PathBuf,
    http: reqwest::Client,
    accounts_base: String,
    api_base: String,
    device_name: String,
}

impl SpotifyClient {
    /// Load `token_path` and build a client. If the file is missing or
    /// malformed, the returned client is in a `Degraded` state. The skill
    /// (and any caller) should check `is_degraded().await` before issuing
    /// requests; bare requests return `SpotifyError::Degraded`.
    ///
    /// Sync (no network I/O at construction — refresh runs lazily on first
    /// use), so `ServerState::new` can stay sync.
    pub fn from_token_file(token_path: impl Into<PathBuf>) -> Self {
        let token_path = token_path.into();
        let (persisted, degraded_reason) = match Self::read_token(&token_path) {
            Ok(tok) => (Some(tok), None),
            Err(reason) => {
                warn!(
                    target: "spotify",
                    token_path = %token_path.display(),
                    reason = %reason,
                    "SpotifyClient degraded at boot — run `make spotify-auth` and scp the token to the orchestrator host"
                );
                (None, Some(reason))
            }
        };
        Self::new_with_state(token_path, persisted, degraded_reason)
    }

    fn new_with_state(
        token_path: PathBuf,
        persisted: Option<PersistedToken>,
        degraded_reason: Option<String>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                persisted,
                degraded_reason,
                access_token: None,
                access_expires_at: None,
            })),
            token_path,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .expect("building reqwest client"),
            accounts_base: ACCOUNTS_DEFAULT.to_string(),
            api_base: API_DEFAULT.to_string(),
            device_name: "Radiobox".to_string(),
        }
    }

    /// Test hook: override the Spotify accounts + Web API base URLs so
    /// tests can point at a wiremock server. Not exposed outside tests.
    #[cfg(test)]
    pub(crate) fn with_endpoints(mut self, accounts: String, api: String) -> Self {
        self.accounts_base = accounts;
        self.api_base = api;
        self
    }

    /// Returns `Some(reason)` if the client is degraded and can't serve
    /// requests; `None` if it has at least loaded a refresh_token.
    pub async fn is_degraded(&self) -> Option<String> {
        let g = self.inner.lock().await;
        g.degraded_reason.clone()
    }

    fn read_token(path: &Path) -> Result<PersistedToken, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("read {}: {}", path.display(), e))?;
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {}", path.display(), e))
    }

    /// Force a refresh now. Writes the rotated refresh_token (if any) back
    /// to disk. On success the in-memory access_token is updated.
    pub async fn refresh(&self) -> Result<(), SpotifyError> {
        let mut guard = self.inner.lock().await;
        self.do_refresh(&mut guard).await
    }

    async fn do_refresh(&self, guard: &mut Inner) -> Result<(), SpotifyError> {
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

        let parsed: RefreshResponse =
            serde_json::from_str(&body).map_err(|e| SpotifyError::Unreachable(format!("parse token resp: {}: body={}", e, body)))?;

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
    async fn access_token(&self) -> Result<String, SpotifyError> {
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

    /// Send an API request, auto-refreshing once on 401.
    async fn api_request(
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

    /// Thin wrapper: freeform-only search. Callers that haven't
    /// migrated to structured fields use this. Equivalent to building
    /// a `StructuredQuery::from_query(q)` and calling
    /// [`search_structured`](Self::search_structured).
    pub async fn search(&self, query: &str) -> Result<SearchOutcome, SpotifyError> {
        self.search_structured(&StructuredQuery::from_query(query))
            .await
    }

    /// Structured-field search. Serialises the populated fields into
    /// Spotify's `q=field:"value"` syntax (per the Web API docs) and
    /// selects `type=` from the dominant field:
    ///
    /// - `track:` → `type=track`
    /// - `album:` → `type=album`
    /// - `playlist:` → `type=playlist` (no field-filter, since
    ///   Spotify's `playlist:` filter isn't documented — pass the
    ///   playlist name as a bare query)
    /// - `artist:` only → `type=artist,album,playlist` (current
    ///   heuristic territory)
    /// - `genre`/`year` only → `type=track,album` (genre/year apply
    ///   to both)
    /// - no structured fields → `type=artist,album,playlist` with
    ///   the freeform `query` blob
    pub async fn search_structured(
        &self,
        q: &StructuredQuery,
    ) -> Result<SearchOutcome, SpotifyError> {
        if q.is_empty() {
            return Err(SpotifyError::Validation("empty query".to_string()));
        }
        let (query_str, types) = build_search_query(q);
        if query_str.trim().is_empty() {
            return Err(SpotifyError::Validation("empty query".to_string()));
        }
        let path = format!(
            "/v1/search?type={}&limit=5&q={}",
            types,
            urlencode(&query_str)
        );
        let resp = self.api_request(Method::GET, &path, None).await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/search HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: SearchResponse = serde_json::from_str(&text)
            .map_err(|e| SpotifyError::Unreachable(format!("parse search: {}: {}", e, text)))?;
        Ok(Self::resolve_outcome(parsed, q))
    }

    /// Resolve a parsed search response into a single pick using the
    /// structured-field cascade (design Decision 4):
    ///
    /// 1. `track` field → top track.
    /// 2. `album` field → top album.
    /// 3. `playlist` field → Spotify-owned playlist (else top
    ///    playlist by any owner).
    /// 4. `artist`-only or no fields → fallback heuristic
    ///    (artist-exact → Spotify-owned playlist → top album →
    ///    fallback playlist).
    fn resolve_outcome(parsed: SearchResponse, q: &StructuredQuery) -> SearchOutcome {
        let tracks: Vec<RawTrack> = parsed
            .tracks
            .map(|t| t.items.into_iter().flatten().collect())
            .unwrap_or_default();
        let albums: Vec<RawAlbum> = parsed
            .albums
            .map(|a| a.items.into_iter().flatten().collect())
            .unwrap_or_default();
        let playlists: Vec<RawPlaylist> = parsed
            .playlists
            .map(|p| p.items.into_iter().flatten().collect())
            .unwrap_or_default();
        let artists: Vec<RawArtist> = parsed
            .artists
            .map(|a| a.items.into_iter().flatten().collect())
            .unwrap_or_default();

        // 1. Track field set → top track.
        if has_value(&q.track) {
            if let Some(t) = tracks.first() {
                return SearchOutcome::Pick(SearchResult {
                    uri: t.uri.clone(),
                    name: t.name.clone(),
                    kind: ContextKind::Track,
                });
            }
            return SearchOutcome::Empty;
        }

        // 2. Album field set → top album.
        if has_value(&q.album) {
            if let Some(a) = albums.first() {
                return SearchOutcome::Pick(SearchResult {
                    uri: a.uri.clone(),
                    name: a.name.clone(),
                    kind: ContextKind::Album,
                });
            }
            return SearchOutcome::Empty;
        }

        // 3a. Genre/year-only path: prefer top album, else top track
        //     (per spec scenario "User asks to play a genre or
        //     mood"). Routed *before* the playlist/legacy paths
        //     because genre/year intent is about content, not curated
        //     playlists.
        if !has_value(&q.artist)
            && !has_value(&q.playlist)
            && (has_value(&q.genre) || has_value(&q.year))
        {
            if let Some(a) = albums.first() {
                return SearchOutcome::Pick(SearchResult {
                    uri: a.uri.clone(),
                    name: a.name.clone(),
                    kind: ContextKind::Album,
                });
            }
            if let Some(t) = tracks.first() {
                return SearchOutcome::Pick(SearchResult {
                    uri: t.uri.clone(),
                    name: t.name.clone(),
                    kind: ContextKind::Track,
                });
            }
            return SearchOutcome::Empty;
        }

        // 3. Playlist field set → Spotify-owned playlist preferred,
        //    else top playlist.
        if has_value(&q.playlist) {
            if let Some(p) = playlists
                .iter()
                .find(|p| p.owner.as_ref().is_some_and(|o| o.id == "spotify"))
            {
                return SearchOutcome::Pick(SearchResult {
                    uri: p.uri.clone(),
                    name: p.name.clone(),
                    kind: ContextKind::Playlist,
                });
            }
            if let Some(p) = playlists.first() {
                return SearchOutcome::Pick(SearchResult {
                    uri: p.uri.clone(),
                    name: p.name.clone(),
                    kind: ContextKind::Playlist,
                });
            }
            return SearchOutcome::Empty;
        }

        // 4. Fallback heuristic. The artist-exact-match shortcut uses
        //    either the `artist` field or the freeform `query` (which
        //    is what callers pre-migration pass in).
        let label = q
            .artist
            .as_deref()
            .or(q.query.as_deref())
            .unwrap_or("")
            .trim();
        let normalised_q = normalise_for_match(label);
        if !normalised_q.is_empty() {
            if let Some(top) = artists.first() {
                if normalise_for_match(&top.name) == normalised_q {
                    return SearchOutcome::Pick(SearchResult {
                        uri: top.uri.clone(),
                        name: top.name.clone(),
                        kind: ContextKind::Artist,
                    });
                }
            }
        }
        if let Some(p) = playlists
            .iter()
            .find(|p| p.owner.as_ref().is_some_and(|o| o.id == "spotify"))
        {
            return SearchOutcome::Pick(SearchResult {
                uri: p.uri.clone(),
                name: p.name.clone(),
                kind: ContextKind::Playlist,
            });
        }
        if let Some(a) = albums.first() {
            return SearchOutcome::Pick(SearchResult {
                uri: a.uri.clone(),
                name: a.name.clone(),
                kind: ContextKind::Album,
            });
        }
        if let Some(p) = playlists.first() {
            return SearchOutcome::Pick(SearchResult {
                uri: p.uri.clone(),
                name: p.name.clone(),
                kind: ContextKind::Playlist,
            });
        }

        SearchOutcome::Empty
    }

    /// 3.8 — Transfer to `device_id` (if not active) then start the
    /// context. We do the two-step explicitly so failures are
    /// attributable (transfer vs play).
    ///
    /// Shape A (this implementation): when `device.is_active == false`
    /// we issue `PUT /v1/me/player` (transfer, `play: false`) followed
    /// by `PUT /v1/me/player/play` with the new `context_uri` /
    /// `uris`. When the device is already active we skip the transfer
    /// entirely (verified by `play_context_skips_transfer_when_active`),
    /// so warm playback is a single round trip.
    ///
    /// We do NOT use `transfer(play: true)` to collapse the two calls:
    /// per Spotify's docs, the `play` flag on `/v1/me/player` restarts
    /// whatever was playing on the previous device — there is no
    /// documented shape that atomically transfers AND starts a new
    /// `context_uri`. The active-device skip is the only optimisation
    /// worth taking. See `.scratch/spotify-transfer-play-true/`.
    pub async fn play_context(
        &self,
        context_uri: &str,
        kind: &ContextKind,
        device: &DeviceInfo,
    ) -> Result<(), SpotifyError> {
        if !device.is_active {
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
                    return Err(SpotifyError::Unreachable(format!(
                        "transfer HTTP {}: {}",
                        status, text
                    )));
                }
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
            ContextKind::Track => serde_json::json!({ "uris": [context_uri] }),
            ContextKind::Album | ContextKind::Playlist | ContextKind::Artist => {
                serde_json::json!({ "context_uri": context_uri })
            }
        };
        let path = format!("/v1/me/player/play?device_id={}", urlencode(&device.id));
        let resp = self.api_request(Method::PUT, &path, Some(body)).await?;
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
                "play HTTP {}: {}",
                status, text
            )));
        }
        Err(SpotifyError::Rejected {
            status: status.as_u16(),
            body: text,
        })
    }

    /// 3.9 — PUT /v1/me/player/pause.
    pub async fn pause(&self) -> Result<(), SpotifyError> {
        self.player_action("/v1/me/player/pause").await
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
        let parsed: CurrentlyPlayingResponse = serde_json::from_str(&text)
            .map_err(|e| SpotifyError::Unreachable(format!("parse currently-playing: {}: {}", e, text)))?;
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
        self.player_action_no_active_session(&path, Method::POST).await
    }

    /// POST /v1/me/player/previous — skip to previous track. 404 → NoActiveSession.
    pub async fn previous(&self) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!("/v1/me/player/previous?device_id={}", urlencode(&device_id));
        self.player_action_no_active_session(&path, Method::POST).await
    }

    /// PUT /v1/me/player/seek?position_ms=0 — seek to beginning of track.
    /// 404 → NoActiveSession.
    pub async fn restart_track(&self) -> Result<(), SpotifyError> {
        let device_id = self.resolve_device_id().await?;
        let path = format!(
            "/v1/me/player/seek?position_ms=0&device_id={}",
            urlencode(&device_id)
        );
        self.player_action_no_active_session(&path, Method::PUT).await
    }

    /// PUT /v1/me/player/volume?volume_percent=<n> — set volume.
    /// `percent` is clamped to [0, 100] (u8 already limits to 255; the
    /// Spotify API rejects > 100, so we clamp explicitly).
    /// Returns the value actually written.
    /// 404 → NoActiveSession.
    pub async fn set_volume(&self, percent: u8) -> Result<u8, SpotifyError> {
        let clamped = percent.min(100);
        let device_id = self.resolve_device_id().await?;
        let path = format!(
            "/v1/me/player/volume?volume_percent={}&device_id={}",
            clamped,
            urlencode(&device_id)
        );
        self.player_action_no_active_session(&path, Method::PUT).await?;
        Ok(clamped)
    }

    /// GET /v1/me/player — return current playback state including volume.
    /// 204 (nothing playing) → Ok(None).
    pub async fn get_playback_state(&self) -> Result<Option<PlaybackState>, SpotifyError> {
        let resp = self.api_request(Method::GET, "/v1/me/player", None).await?;
        let status = resp.status();
        if status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/me/player HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: PlayerStateResponse = serde_json::from_str(&text).map_err(|e| {
            SpotifyError::Unreachable(format!("parse /me/player: {}: {}", e, text))
        })?;
        Ok(Some(PlaybackState {
            volume_percent: parsed.device.volume_percent.unwrap_or(0),
            is_playing: parsed.is_playing,
        }))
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

/// Lowercase + drop non-alphanumerics. Used to compare a user's
/// query against an artist's canonical name. Handles the obvious
/// variants: case ("Blur" vs "blur"), hyphens ("a-ha" vs "aha"),
/// apostrophes ("women's hour" vs "womens hour"), spaces inside
/// multi-word names. Exact-after-normalisation is intentionally
/// strict — a partial match like "blue" vs "Blur" is NOT a hit,
/// because we'd rather fall through to the LLM rerank than guess.
fn normalise_for_match(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn has_value(field: &Option<String>) -> bool {
    field.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// Build the Spotify search URL's `q=` blob + the `type=` list from a
/// [`StructuredQuery`]. Field values containing whitespace are quoted
/// (per Spotify's docs); the type is derived from the dominant field
/// (see [`SpotifyClient::search_structured`] for the cascade).
///
/// Returned types use Spotify's comma-separated form ("track" vs
/// "track,album"). The URL encoding is applied by the caller.
pub(crate) fn build_search_query(q: &StructuredQuery) -> (String, &'static str) {
    fn trimmed(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    fn push_field(parts: &mut Vec<String>, name: &str, value: &Option<String>) {
        if let Some(v) = trimmed(value) {
            parts.push(format!("{}:{}", name, quote_if_needed(v)));
        }
    }

    let mut parts: Vec<String> = Vec::new();
    push_field(&mut parts, "track", &q.track);
    push_field(&mut parts, "album", &q.album);

    // `artist:` field filter is only useful when combined with
    // `track:` or `album:`. Spec's artist-only scenario (`play the
    // Beatles on Spotify`) wants a bare `q=the Beatles` against
    // `type=artist,album,playlist` so Spotify's relevance picks the
    // artist by name. The legacy heuristic then exact-matches.
    let artist_with_other = has_value(&q.track) || has_value(&q.album);
    if artist_with_other {
        push_field(&mut parts, "artist", &q.artist);
    } else if let Some(v) = trimmed(&q.artist) {
        parts.push(v.to_string());
    }

    push_field(&mut parts, "genre", &q.genre);
    push_field(&mut parts, "year", &q.year);

    // `playlist:` isn't a documented Spotify field filter — pass the
    // playlist name as a bare query when we want playlist results.
    if let Some(v) = trimmed(&q.playlist) {
        parts.push(v.to_string());
    }

    if parts.is_empty() {
        if let Some(v) = trimmed(&q.query) {
            parts.push(v.to_string());
        }
    }

    let types: &'static str = if has_value(&q.track) {
        "track"
    } else if has_value(&q.album) {
        "album"
    } else if has_value(&q.playlist) {
        "playlist"
    } else if has_value(&q.artist) {
        "artist,album,playlist"
    } else if has_value(&q.genre) || has_value(&q.year) {
        "track,album"
    } else {
        "artist,album,playlist"
    };

    (parts.join(" "), types)
}

/// Wrap whitespace-containing values in `"..."` for Spotify's field-
/// filter syntax. Embedded double quotes are stripped (Spotify's
/// query parser doesn't document an escape sequence; the safest move
/// is to drop them rather than risk an unparseable `q=`). Single-
/// word values are passed bare since Spotify accepts both forms.
fn quote_if_needed(v: &str) -> String {
    if v.contains(char::is_whitespace) {
        format!("\"{}\"", v.replace('"', ""))
    } else {
        v.to_string()
    }
}

fn urlencode(s: &str) -> String {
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

#[derive(Deserialize, Debug)]
struct RefreshResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    scope: Option<String>,
}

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

#[derive(Deserialize, Debug)]
struct SearchResponse {
    #[serde(default)]
    artists: Option<SearchPage<RawArtist>>,
    #[serde(default)]
    albums: Option<SearchPage<RawAlbum>>,
    #[serde(default)]
    playlists: Option<SearchPage<RawPlaylist>>,
    #[serde(default)]
    tracks: Option<SearchPage<RawTrack>>,
}

#[derive(Deserialize, Debug)]
struct RawTrack {
    uri: String,
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    popularity: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct RawArtist {
    uri: String,
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    popularity: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct SearchPage<T> {
    items: Vec<Option<T>>,
}

#[derive(Deserialize, Debug)]
struct RawAlbum {
    uri: String,
    name: String,
    popularity: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct RawPlaylist {
    uri: String,
    name: String,
    #[serde(default)]
    owner: Option<RawPlaylistOwner>,
}

#[derive(Deserialize, Debug)]
struct RawPlaylistOwner {
    id: String,
}

#[derive(Deserialize, Debug)]
struct CurrentlyPlayingResponse {
    progress_ms: Option<u64>,
    item: Option<CurrentItem>,
}

#[derive(Deserialize, Debug)]
struct PlayerStateResponse {
    device: PlayerDevice,
    is_playing: bool,
}

#[derive(Deserialize, Debug)]
struct PlayerDevice {
    volume_percent: Option<u8>,
}

#[derive(Deserialize, Debug)]
struct CurrentItem {
    name: String,
    duration_ms: Option<u64>,
    artists: Option<Vec<CurrentArtist>>,
}

#[derive(Deserialize, Debug)]
struct CurrentArtist {
    name: String,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod build_search_query_tests {
    use super::{build_search_query, StructuredQuery};

    #[test]
    fn track_plus_artist_uses_field_filters_and_track_type() {
        let q = StructuredQuery {
            track: Some("running up that hill".to_string()),
            artist: Some("placebo".to_string()),
            ..Default::default()
        };
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "track:\"running up that hill\" artist:placebo");
        assert_eq!(types, "track");
    }

    #[test]
    fn album_plus_artist_uses_field_filters_and_album_type() {
        let q = StructuredQuery {
            album: Some("white album".to_string()),
            artist: Some("the beatles".to_string()),
            ..Default::default()
        };
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "album:\"white album\" artist:\"the beatles\"");
        assert_eq!(types, "album");
    }

    #[test]
    fn artist_only_emits_bare_query_with_full_type_set() {
        // Per spec: "play the Beatles on Spotify" →
        // `q=the%20Beatles&type=artist,album,playlist`. NO `artist:`
        // field prefix when artist is the only structured field.
        let q = StructuredQuery {
            artist: Some("the Beatles".to_string()),
            ..Default::default()
        };
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "the Beatles");
        assert_eq!(types, "artist,album,playlist");
    }

    #[test]
    fn playlist_only_emits_bare_query_with_playlist_type() {
        // `playlist:` is NOT a documented Spotify field filter.
        let q = StructuredQuery {
            playlist: Some("release radar".to_string()),
            ..Default::default()
        };
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "release radar");
        assert_eq!(types, "playlist");
    }

    #[test]
    fn genre_and_year_use_field_filters_and_track_album_type() {
        let q = StructuredQuery {
            genre: Some("jazz".to_string()),
            year: Some("1960-1969".to_string()),
            ..Default::default()
        };
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "genre:jazz year:1960-1969");
        assert_eq!(types, "track,album");
    }

    #[test]
    fn freeform_only_emits_bare_query_with_full_type_set() {
        let q = StructuredQuery::from_query("that obscure thing");
        let (qs, types) = build_search_query(&q);
        assert_eq!(qs, "that obscure thing");
        assert_eq!(types, "artist,album,playlist");
    }

    #[test]
    fn whitespace_values_are_double_quoted_in_field_filters() {
        let q = StructuredQuery {
            track: Some("song name with spaces".to_string()),
            artist: Some("singleword".to_string()),
            ..Default::default()
        };
        let (qs, _) = build_search_query(&q);
        assert!(qs.contains("track:\"song name with spaces\""));
        assert!(qs.contains("artist:singleword"));
    }
}
