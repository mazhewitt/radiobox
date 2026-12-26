//! Spotify Web API client + provider state.
//!
//! Owns the refresh_token, gates concurrent refresh behind a Mutex, and
//! exposes the small surface the SpotifySkill / playback_control / now_playing
//! handlers need. Split by API surface:
//!
//! - `types` — `Provider`, `SpotifyError`, `ContextKind`, `StructuredQuery`,
//!   `SearchResult`, `SearchOutcome`, `DeviceInfo`, `NowPlaying`
//! - `token` — refresh / persistence / degraded state (`is_degraded`,
//!   `refresh`, `access_token`)
//! - `http_client` — `api_request` + 401 retry, `lookup_device_by_name`
//! - `search` — `search`, `search_structured`, query builder, result picker
//! - `playback` — `play_context`, `pause`, `resume`, `currently_playing`,
//!   `next`, `previous`, `restart_track`
//!
//! Token lifecycle (D3 + the live test that confirmed Spotify rotates
//! eagerly): every refresh inspects the response for a new `refresh_token`
//! and atomic-rewrites the on-disk JSON if Spotify rotated. Skipping that
//! write makes the next refresh return HTTP 400 (verified on the bootstrap
//! smoke).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use tracing::warn;

pub mod autoresume;
mod episodes;
mod http_client;
mod playback;
pub mod refusal;
mod search;
#[cfg(test)]
mod tests_common;
mod token;
mod types;

pub use episodes::{show_id_from_uri, EpisodeMeta};
// Selection internals are crate-private: the only caller is the Spotify
// skill layer. Keeping them `pub(crate)` prevents an external caller from
// reaching `select_episode`'s `Unrecognised` "default latest" arm.
pub(crate) use crate::episode_selector::{
    classify_episode_selector, select_episode, EpisodeSelector, Numerals, SelectErr,
};
pub(crate) use episodes::EPISODE_PAGE_LIMIT;

pub use types::{
    ContextKind, DeviceInfo, NowPlaying, Provider, SearchOutcome, SearchResult, SpotifyError,
    StructuredQuery,
};

const ACCOUNTS_DEFAULT: &str = "https://accounts.spotify.com";
const API_DEFAULT: &str = "https://api.spotify.com";
const ACCOUNTS_BASE_ENV: &str = "RADIOBOX_SPOTIFY_ACCOUNTS_BASE";
const API_BASE_ENV: &str = "RADIOBOX_SPOTIFY_API_BASE";
const REFRESH_LEEWAY: Duration = Duration::from_secs(5 * 60);
/// Default for [`SpotifyClient::play_confirm_timeout`] (the spec default of the
/// auto-resume confirmation window).
const DEFAULT_PLAY_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolve a Spotify base URL from `env_var`, falling back to `default` when
/// the variable is unset or blank. Unset → real Spotify (the Pi); set → a
/// mock or alternate endpoint (the dev VM). Only *where* requests are sent
/// changes — the request shapes are identical to the real-Spotify path.
/// Read once at startup into `Config.subsystems.spotify_*_base`; the server
/// applies them with [`SpotifyClient::with_endpoints`].
pub(crate) fn resolve_bases(get: crate::config::subsystems::EnvLookup<'_>) -> (String, String) {
    (
        resolve_base_value(get(ACCOUNTS_BASE_ENV), ACCOUNTS_DEFAULT),
        resolve_base_value(get(API_BASE_ENV), API_DEFAULT),
    )
}

/// Pure inner: chosen so the override branch is testable without mutating
/// process-global env in parallel tests.
fn resolve_base_value(env_val: Option<String>, default: &str) -> String {
    env_val
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

#[derive(Debug)]
pub(in crate::spotify) struct Inner {
    /// `None` once we've entered the degraded path; otherwise the latest
    /// on-disk persistent state.
    pub(in crate::spotify) persisted: Option<token::PersistedToken>,
    /// Reason recorded when we slipped into degraded state, surfaced to
    /// the skill so it can map to a spoken error.
    pub(in crate::spotify) degraded_reason: Option<String>,
    /// In-memory access token. `None` until first successful refresh.
    pub(in crate::spotify) access_token: Option<String>,
    /// Monotonic deadline after which we treat the access token as stale.
    pub(in crate::spotify) access_expires_at: Option<Instant>,
}

pub struct SpotifyClient {
    pub(in crate::spotify) inner: Arc<Mutex<Inner>>,
    pub(in crate::spotify) token_path: PathBuf,
    pub(in crate::spotify) http: reqwest::Client,
    pub(in crate::spotify) accounts_base: String,
    pub(in crate::spotify) api_base: String,
    pub(in crate::spotify) device_name: String,
    /// Own-pause / librespot player-event bookkeeping for the post-driftwatch
    /// auto-resume guard. See [`autoresume`].
    pub activity: autoresume::PlayerActivity,
    /// Id of the Connect device the last successful `play_context` started
    /// playback on. The wake-word pause is aimed at it (see
    /// [`SpotifyClient::pause_played_device`]). `None` until a play succeeds.
    pub(in crate::spotify) played_device_id: Arc<std::sync::Mutex<Option<String>>>,
    /// How long a play that Spotify answered with 403 "Restriction violated"
    /// waits for librespot's `playing` event before it counts as failed.
    pub(in crate::spotify) play_confirm_timeout: Duration,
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
        let (persisted, degraded_reason) = match token::read_token(&token_path) {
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
        persisted: Option<token::PersistedToken>,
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
            activity: autoresume::PlayerActivity::default(),
            played_device_id: Arc::default(),
            play_confirm_timeout: DEFAULT_PLAY_CONFIRM_TIMEOUT,
        }
    }

    /// Construct a degraded SpotifyClient suitable for tests that need a
    /// `SpotifySkill` instance for prompt-fragment / tool-subset shape
    /// checks. The client is permanently degraded — it will never refresh
    /// a token and any dispatch through it returns `SpotifyError::Degraded`.
    ///
    /// Used by:
    /// - `skills/spotify/` unit tests
    /// - `skills/assembly_snapshot_tests.rs`
    /// - `tests/corpus_routing_matrix.rs` (the routing-matrix observability
    ///   test that builds its own router from raw skills)
    ///
    /// Not for production use — `ServerState::new` MUST always call
    /// `from_token_file` so a missing token surfaces as a boot-time WARN.
    /// (Marked `pub` rather than `#[cfg(test)]` because integration tests
    /// in `crates/radiobox-orchestrator/tests/` are a separate crate and
    /// cannot access `pub(crate)`.)
    pub fn degraded_for_test() -> Self {
        Self::new_with_state(
            std::path::PathBuf::from("/dev/null/__spotify_test_stub__"),
            None,
            Some("test stub — not dispatched against".to_string()),
        )
    }

    /// Override the Spotify accounts + Web API base URLs. Production applies
    /// `Config.subsystems.spotify_*_base` here (env
    /// `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` / `_API_BASE`: a mock on the dev VM);
    /// tests point it at a wiremock server.
    pub fn with_endpoints(mut self, accounts: String, api: String) -> Self {
        self.accounts_base = accounts;
        self.api_base = api;
        self
    }

    /// Override how long a refused play waits for librespot to report
    /// `playing`. Production applies `Config.autoresume_confirm_timeout_ms`,
    /// the same bound the auto-resume gives librespot to start.
    pub fn with_play_confirm_timeout(mut self, timeout: Duration) -> Self {
        self.play_confirm_timeout = timeout;
        self
    }

    /// Test seam: remember `id` as the device the last play started on, as a
    /// successful `play_context` would.
    #[cfg(test)]
    pub(crate) fn seed_played_device_for_test(&self, id: &str) {
        *self.played_device_id.lock().unwrap() = Some(id.to_string());
    }
}

#[cfg(test)]
mod base_url_tests {
    use super::*;

    #[test]
    fn resolve_base_value_falls_back_when_unset_or_blank() {
        assert_eq!(resolve_base_value(None, ACCOUNTS_DEFAULT), ACCOUNTS_DEFAULT);
        assert_eq!(
            resolve_base_value(Some("   ".to_string()), API_DEFAULT),
            API_DEFAULT
        );
    }

    #[test]
    fn resolve_base_value_prefers_configured_override() {
        assert_eq!(
            resolve_base_value(Some("http://127.0.0.1:8899".to_string()), API_DEFAULT),
            "http://127.0.0.1:8899"
        );
    }

    // spec: spotify-dev-mock/production-default-targets-real-spotify
    #[test]
    fn constructed_client_defaults_to_real_spotify() {
        // No RADIOBOX_SPOTIFY_*_BASE set in the test process → real endpoints,
        // exactly as on the Pi.
        let client = SpotifyClient::degraded_for_test();
        assert_eq!(client.accounts_base, ACCOUNTS_DEFAULT);
        assert_eq!(client.api_base, API_DEFAULT);
    }
}
