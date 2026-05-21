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

mod http_client;
mod playback;
mod search;
#[cfg(test)]
mod tests_common;
mod token;
mod types;

pub use types::{
    ContextKind, DeviceInfo, NowPlaying, Provider, SearchOutcome, SearchResult, SpotifyError,
    StructuredQuery,
};

const ACCOUNTS_DEFAULT: &str = "https://accounts.spotify.com";
const API_DEFAULT: &str = "https://api.spotify.com";
const REFRESH_LEEWAY: Duration = Duration::from_secs(5 * 60);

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
        }
    }

    /// Constructor for `LlmAggregate::from_skills` prompt assembly only.
    ///
    /// Returns a client that is permanently degraded by design — it has no
    /// token path, no refresh token, and will never be dispatched against.
    /// It exists solely so `SpotifySkill` can supply `system_prompt_fragment`
    /// and `tool_subset` to the aggregator without touching the real token
    /// file. Real dispatch goes through `ctx.state.spotify_client`.
    ///
    /// Unlike `from_token_file`, this constructor does NOT emit
    /// `WARN SpotifyClient degraded` on construction.
    pub fn for_prompt_assembly() -> Self {
        Self::new_with_state(
            std::path::PathBuf::from("/dev/null/__spotify_prompt_assembly_stub__"),
            None,
            Some("prompt-assembly stub — not dispatched against".to_string()),
        )
    }

    /// Test hook: override the Spotify accounts + Web API base URLs so
    /// tests can point at a wiremock server. Not exposed outside tests.
    #[cfg(test)]
    pub(crate) fn with_endpoints(mut self, accounts: String, api: String) -> Self {
        self.accounts_base = accounts;
        self.api_base = api;
        self
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing::subscriber::with_default;
    use tracing::Level;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::Layer;

    use super::SpotifyClient;

    #[test]
    fn for_prompt_assembly_does_not_warn() {
        #[derive(Default)]
        struct CaptureLayer {
            events: Arc<Mutex<Vec<(Level, &'static str, String)>>>,
        }
        impl<S: tracing::Subscriber> Layer<S> for CaptureLayer {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _ctx: tracing_subscriber::layer::Context<'_, S>,
            ) {
                struct V(String);
                impl tracing::field::Visit for V {
                    fn record_debug(
                        &mut self,
                        _f: &tracing::field::Field,
                        v: &dyn std::fmt::Debug,
                    ) {
                        use std::fmt::Write;
                        let _ = write!(&mut self.0, "{:?} ", v);
                    }
                }
                let mut v = V(String::new());
                event.record(&mut v);
                let meta = event.metadata();
                self.events
                    .lock()
                    .unwrap()
                    .push((*meta.level(), meta.target(), v.0));
            }
        }

        let captured: Arc<Mutex<Vec<(Level, &'static str, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let layer = CaptureLayer {
            events: Arc::clone(&captured),
        };
        let subscriber = tracing_subscriber::registry().with(layer);

        with_default(subscriber, || {
            let _ = SpotifyClient::for_prompt_assembly();
        });

        let events = captured.lock().unwrap();
        let spotify_warns: Vec<_> = events
            .iter()
            .filter(|(l, tgt, _)| *l == Level::WARN && *tgt == "spotify")
            .collect();
        assert!(
            spotify_warns.is_empty(),
            "for_prompt_assembly() must not emit any spotify-target WARN; got: {:?}",
            spotify_warns
        );
    }
}
