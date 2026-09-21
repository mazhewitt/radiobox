use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use reqwest::Client;
use serde::Serialize;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use tokio::sync::{mpsc, Mutex, RwLock};

use crate::activations::{ActivationConfig, ActivationWriter};
use crate::chime::ChimeCoordinator;
use crate::config::Config;
use crate::conversation::Conversation;
use crate::preferences::Preferences;
use crate::satellite_client::SatelliteClient;
use crate::skills::mr_green_loader::{MrGreenApiLoader, ReqwestMrGreenClient};
use crate::skills::{
    BbcSkill, LlmAggregate, LlmFallthroughSkill, MathsSkill, NowPlayingSkill, PickerConfig,
    PlaybackControlSkill, ReclaimSpeakerSkill, ShoppingListSkill, SkillRegistry, SkillRouter,
    SpotifySkill, StopEverythingSkill, TimerSkill, WasteCollectionSkill, WeatherSkill,
};
use crate::spotify::{Provider, SpotifyClient};
use crate::timer::{spawn_poller, SystemClock, TimerFireEvent, TimerService};
use crate::tts::{self, TtsClient};
use crate::waste_schedule::{self, EmbeddedYamlLoader, StreamLoaderRegistry, WasteSchedule};
use crate::weather_client::{Geocoder, WeatherClient};
use crate::whatsapp::BridgeClient;
use crate::whatsapp_inbound::DedupLru;
use radiobox_asr_client::AsrClient;
use radiobox_voice::VoiceConfig;

pub struct ServerState {
    pub config: Arc<Config>,
    pub client: Client,
    pub started_at: String,
    pub version: &'static str,
    pub health_cache: RwLock<HealthCache>,
    pub last_playback: RwLock<NowPlayingState>,
    pub tts_client: Option<Arc<TtsClient>>,
    pub whatsapp_client: Arc<BridgeClient>,
    /// HTTP client for the satellite container (chime + canned WAV
    /// dispatch). One pooled `reqwest::Client` shared across every
    /// satellite call site.
    pub satellite_client: Arc<SatelliteClient>,
    pub timer_service: Arc<TimerService>,
    pub chime: Arc<ChimeCoordinator>,
    pub activation_writer: Arc<ActivationWriter>,
    pub skill_router: Arc<SkillRouter>,
    /// Registry-assembled voice-help topic set (`voice-help` capability).
    /// Read by `skills::help::dispatch_help` to serve the authored answer
    /// ladder; built once at boot from each registered skill's
    /// `help_fragment()`.
    pub help_catalog: Arc<crate::skills::HelpCatalog>,
    pub preferences: Arc<Preferences>,
    pub weather_client: Arc<WeatherClient>,
    /// Open-meteo geocoder for per-query location override on
    /// `weather_query`. Pre-seeded at startup with the household default
    /// so default-location queries never incur a geocoder fetch.
    pub geocoder: Arc<Geocoder>,
    pub voice_config: Arc<VoiceConfig>,
    /// Aggregator system prompt + tools, warmed on every tick of
    /// `warm_inference_services` so the ~9.7k-token prefix stays in
    /// Ollama's prefix cache between turns (see `ollama::warmup_prefix`).
    pub aggregator_warm_prefix: Arc<radiobox_voice::ollama::WarmPrefix>,
    /// Persistent ASR gRPC client. Constructed once from `config.asr_url`
    /// at boot so every `/listen` reuses one `tonic::transport::Channel`
    /// instead of opening a fresh TCP+HTTP/2 connection per call.
    pub asr: Arc<AsrClient>,
    /// Spotify Web API client. Constructed unconditionally at boot;
    /// if the token file is missing/malformed it enters its degraded
    /// state and `SpotifySkill` returns the spoken "not authorised"
    /// error instead of crashing the orchestrator.
    pub spotify_client: Arc<SpotifyClient>,
    /// Orchestrator side of the kitchen Spotify-speaker reclaim mechanism:
    /// drops a sentinel for the host trigger and polls for `Radiobox` to
    /// re-register. Built unconditionally; honours `config.reclaim_enabled`
    /// as a kill-switch. See [`crate::reclaim`] and
    /// `reclaim-kitchen-spotify-speaker`.
    pub reclaim: Arc<crate::reclaim::ReclaimClient>,
    /// Orchestrator side of the degraded force-stop fallback: signals the
    /// privilege-separated host trigger to restart librespot (restart-only, no
    /// credential restore) when a user stop/pause finds the Spotify Web API
    /// client `Degraded`. Built unconditionally; honours
    /// `config.forcestop_enabled` as a kill-switch. See [`crate::forcestop`]
    /// and `stop-speaker-when-spotify-degraded`.
    pub forcestop: Arc<crate::forcestop::ForceStopClient>,
    /// Which content provider most recently took ownership of
    /// playback (`Bbc` or `Spotify`). Read by `playback_control` and
    /// `now_playing` to route to the right backend. Written only by
    /// successful content-provider dispatches — never by pause/stop.
    /// See `openspec/changes/add-spotify-playback/design.md` D1.
    pub current_provider: Arc<RwLock<Provider>>,
    /// Per-provider memory of the last successful BBC play (`None` at boot,
    /// never persisted). Read by provider-named resume ("resume the BBC")
    /// to decide warm-unpause vs cold-replay vs "nothing playing". See
    /// `provider-named-resume` design D1.
    pub last_bbc: RwLock<Option<LastBbc>>,
    /// Per-provider memory of the last successful Spotify play (`None` at
    /// boot, never persisted). Read by "resume Spotify". See design D1.
    pub last_spotify: RwLock<Option<LastSpotify>>,
    /// Single owner of the conversation in progress: the wake → listen →
    /// resolve → resume state machine (token mint, intent transitions
    /// Idle/Playing/UserStopped/ListenDucked, chime duck flag, watchdog)
    /// plus the reserved per-turn `epoch` / `SessionId` identity shape.
    /// Every entry point that observes or mutates listen-window state
    /// reaches it through this handle. See [`crate::conversation`].
    pub conversation: Arc<Conversation>,
    /// Cached BBC schedules keyed by (station_pid, date). Used by the
    /// restart-on-live branch of `playback_control` to avoid hammering
    /// Tier 2 across burst restart requests. Entries expire after 30s.
    pub schedule_cache: Arc<RwLock<crate::schedule_cache::ScheduleCache>>,
    /// Dedup LRU for `POST /whatsapp/inbound`, keyed on `message_id`.
    /// In-process only — restarts wipe it. Bridge retries within
    /// ~18s after orchestrator 5xx, so the LRU mainly catches network-
    /// retry duplicates.
    pub whatsapp_inbound_lru: Mutex<DedupLru>,
    /// RFC3339 timestamp of the most recent `POST /whatsapp/inbound`
    /// receipt (dispatched OR dropped). Surfaced on `/health` for
    /// "is the bridge actually pushing?" diagnostics. `None` until the
    /// first receipt after process start.
    pub inbound_last_seen_at: RwLock<Option<String>>,
    /// Hand-curated household waste-collection calendar for the current
    /// year. `None` when no embedded YAML covers the current year — the
    /// skill replies with the freshness failure on every query in that
    /// case, and the orchestrator logs a warn at boot.
    pub waste_schedule: Option<Arc<WasteSchedule>>,
    /// Lighting zones for `ControlLightsSkill`. `Some` when the host has
    /// at least one zone configured in lights.yaml. Held on
    /// `ServerState` so the aggregator-path dispatch
    /// (`dispatch_lights_resolved`) can look up zones by canonical name
    /// — the regex-claim path goes through the skill instance's own
    /// `Arc<LightsRuntime>` instead.
    pub lights_runtime: Option<Arc<crate::skills::control_lights::runtime::LightsRuntime>>,
    /// Per-stream loader registry — dispatches municipal queries to
    /// the embedded YAML and Mr. Green queries to the live API.
    /// Replaces the direct `waste_schedule` read at the dispatch
    /// boundary (`WasteCollectionSkill::dispatch`); the
    /// `waste_schedule` field stays alongside it for code that still
    /// reads the raw municipal calendar.
    pub waste_loader_registry: Arc<StreamLoaderRegistry>,
    /// Config for the content-aware A10 speaker EQ side effect (read from
    /// env at boot). Disabled by default — only the Pi host turns it on.
    pub eq_config: crate::eq::EqConfig,
    /// wake-speaker-warmup: whether non-wake spoken output (WhatsApp / `/say`)
    /// requests a Piper warm-up lead-in. Seeded from
    /// `RADIOBOX_WARMUP_LEAD_IN_ENABLED` at boot (default false); an atomic so
    /// it is toggleable at runtime without a restart.
    pub warmup_lead_in_enabled: std::sync::atomic::AtomicBool,
    /// wake-speaker-warmup: skip the lead-in when the kitchen produced signal
    /// within this many seconds (the amp gate is still open). Seeded from
    /// `RADIOBOX_WARMUP_SKIP_SECS`; default 0 = never skip on idle (the safe
    /// default until the A10 re-arm time is measured, change task 4.5).
    pub warmup_skip_secs: std::sync::atomic::AtomicU64,
    /// wake-speaker-warmup: monotonic time the kitchen last produced spoken
    /// signal (feeds the skip window). `None` until the first spoken output.
    pub warmup_last_signal: std::sync::Mutex<Option<Instant>>,
    /// Cached outcome of the background synthetic ranker-liveness probe.
    /// Written only by the probe task spawned in [`run_server`]; read by
    /// `/health`. `None` until the first probe completes — a never-run
    /// probe must never read as healthy. See [`crate::ranker_probe`].
    pub ranker_probe: Arc<crate::ranker_probe::RankerProbeState>,
    /// Cached outcome of the background synthetic tool-call liveness probe,
    /// written by the SAME background task as `ranker_probe` (one tick runs
    /// both) and read by `/health`. `None` until the first probe completes.
    /// See [`crate::ranker_probe::probe_tool_call_once`].
    pub tool_call_probe: Arc<crate::ranker_probe::ToolCallProbeState>,
    /// Rolling A10 reachability, fed by the EQ applies themselves (an EQ
    /// apply IS the probe — one runs on every play) and read by `/health`.
    /// See [`crate::eq::A10State`].
    pub a10_state: Arc<crate::eq::A10State>,
}

/// Pure warm-up-lead-in decision (wake-speaker-warmup), factored out for unit
/// testing. Warm iff enabled, nothing is playing right now (a live stream
/// already holds the gate open), and the kitchen has been idle at least
/// `skip_secs` since its last spoken signal (0 = always warm on idle).
pub fn warmup_should_lead_in(
    enabled: bool,
    skip_secs: u64,
    playing: bool,
    last_signal: Option<Instant>,
    now: Instant,
) -> bool {
    if !enabled || playing {
        return false;
    }
    if skip_secs == 0 {
        return true;
    }
    match last_signal {
        Some(t) => now.duration_since(t).as_secs() >= skip_secs,
        None => true,
    }
}

#[derive(Debug, Default)]
pub struct HealthCache {
    pub ollama: Option<CachedDependencyHealth>,
    pub resolver: Option<CachedDependencyHealth>,
    pub tts: Option<CachedDependencyHealth>,
    pub whatsapp: Option<CachedDependencyHealth>,
}

#[derive(Debug, Clone)]
pub struct CachedDependencyHealth {
    pub cached_at: Instant,
    pub health: DependencyHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub orchestrator: OrchestratorHealth,
    pub ollama: DependencyHealth,
    pub resolver: DependencyHealth,
    pub tts: DependencyHealth,
    pub whatsapp: WhatsAppHealth,
    pub spotify: SpotifyHealth,
    pub ranker: RankerHealth,
    /// Tool-call liveness (scoped intent extraction / aggregator call shape),
    /// from the same background probe task as `ranker`. Same shape, same
    /// informational-only rule — see [`ToolCallHealth`].
    pub tool_call: ToolCallHealth,
    pub a10: A10Health,
}

/// A10 speaker reachability on /health. Defined in [`crate::eq`] (it IS the
/// EQ path's own counter, not a separate probe) and re-exported here so
/// `/health`'s blocks all resolve from one place.
pub use crate::eq::A10Health;

/// On-demand LLM ranker liveness on /health, from the last background
/// synthetic probe ([`crate::ranker_probe`]).
///
/// Informational ONLY, for exactly the reason the `SpotifyHealth` block
/// below is: /health drives Quadlet `HealthOnFailure=kill`, and a dead
/// Ollama is not an orchestrator liveness failure — the resolution path
/// degrades to deterministic scoring and the box keeps answering. If a
/// degraded ranker flipped the overall response, an Ollama outage would
/// become an orchestrator restart storm, which is strictly worse than the
/// silent-wrong-programme bug this probe exists to catch. This block must
/// therefore never fail the response.
///
/// Read from in-memory state (no network I/O, no awaiting a probe): the
/// probe runs on its own background schedule and only its cached outcome
/// is surfaced here, so /health stays inside its liveness-critical latency
/// budget.
#[derive(Debug, Clone, Serialize)]
pub struct RankerHealth {
    /// `"unknown"` until the first probe completes, then `"ok"` or
    /// `"degraded"`. A never-run probe is deliberately distinct from a
    /// passing one — "unknown" is not "healthy".
    pub status: &'static str,
    /// RFC3339 timestamp of the last *attempted* probe — a degraded probe
    /// stamps this exactly as a passing one does, so the field always answers
    /// "when did we last look?". JSON `null` when
    /// none has run since boot. Serialised as null (not omitted): "the
    /// probe says ok" is meaningless without knowing when it last ran.
    pub last_probe_at: Option<String>,
    /// Why the last probe was degraded (transport failure, malformed
    /// reply, out-of-range/absent index). Absent when the probe passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl From<Option<crate::ranker_probe::RankerProbeResult>> for RankerHealth {
    fn from(last: Option<crate::ranker_probe::RankerProbeResult>) -> Self {
        match last {
            None => Self {
                status: "unknown",
                last_probe_at: None,
                reason: None,
            },
            Some(result) if result.ok => Self {
                status: "ok",
                last_probe_at: Some(result.checked_at),
                reason: None,
            },
            Some(result) => Self {
                status: "degraded",
                last_probe_at: Some(result.checked_at),
                reason: result.reason,
            },
        }
    }
}

/// Tool-call liveness on /health, from the background tool-call probe
/// ([`crate::ranker_probe::probe_tool_call_once`]).
///
/// A structural alias of [`RankerHealth`] — identical wire shape
/// (`status` / `last_probe_at` / optional `reason`), identical
/// never-run-is-`"unknown"` rule, and identical informational-only rule: a
/// model that has stopped emitting tool calls is not an orchestrator liveness
/// failure, and flipping /health would turn it into a restart storm. Aliased
/// rather than duplicated so the two blocks cannot drift.
pub type ToolCallHealth = RankerHealth;

/// Spotify token/client state on /health. Informational ONLY: /health drives
/// Quadlet `HealthOnFailure=kill`, and a revoked token is not a liveness
/// failure — this block must never flip the overall response status, or a
/// dead token becomes a restart storm. Read from in-memory state (no network
/// I/O), so it doesn't threaten the liveness-critical /health latency budget.
#[derive(Debug, Clone, Serialize)]
pub struct SpotifyHealth {
    /// True when a refresh token is loaded in memory.
    pub configured: bool,
    /// True when the client can't serve requests (missing/revoked token).
    pub degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WhatsAppHealth {
    pub reachable: bool,
    pub base_url: String,
    pub last_check: String,
    /// The configured shopping-list group JID (empty if unset).
    pub group_jid: String,
    /// The configured WhatsApp control-group JID for inbound commands
    /// (empty if unset). Per `add-whatsapp-control` D10.
    pub control_group_jid: String,
    /// True when this orchestrator build wires `POST /whatsapp/inbound`.
    /// Always `true` once the change ships — kept as a field so the
    /// bridge / operator can confirm the inbound surface exists.
    pub inbound_listener: bool,
    /// RFC3339 of the most recent inbound webhook receipt (dispatched
    /// OR dropped), or `null` if no webhook has been seen since boot.
    /// Serialised as JSON `null` (not omitted) per the spec's
    /// "null if none received since last restart" requirement.
    pub inbound_last_seen_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrchestratorHealth {
    pub running: bool,
    pub version: String,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyHealth {
    pub reachable: bool,
    pub base_url: String,
    pub last_check: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Whether a recorded BBC play was a live station or on-demand content.
/// Drives the provider-named-resume confirmation wording (live → station/
/// clock-time; on-demand → title) and the cold-replay re-resolve content
/// type. See `provider-named-resume` capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BbcContentKind {
    Live,
    OnDemand,
}

/// Per-provider memory of the most recent successful BBC play. `None` until
/// BBC plays this session; the sole basis for the "nothing playing on the
/// BBC" resume error. Not persisted across restarts. See
/// `provider-named-resume` design D1.
#[derive(Debug, Clone)]
pub struct LastBbc {
    pub kind: BbcContentKind,
    /// Live: the canonical station id (e.g. `bbc_radio_fourfm`). On-demand:
    /// the spoken programme title (for "Resuming <title>").
    pub station_or_title: String,
    /// On-demand only: the programme id and the exact episode played, so a
    /// cold resume replays that episode rather than re-resolving by title
    /// (which could land on a newer one). The resume *position* lives in the
    /// resolver's per-episode memory, never here.
    pub programme_id: Option<String>,
    pub episode_pid: Option<String>,
    /// On-demand only: the PROGRAMME label the item was played under, kept
    /// apart from `station_or_title` (whose shape is timing-dependent — see
    /// `programme_label`). Bare stepping and cold resume speak and re-send
    /// this, never the episode it stepped from. `None` for live and for
    /// memories recorded before this field existed.
    pub programme_title: Option<String>,
}

impl LastBbc {
    /// The PROGRAMME label to speak and to re-send as a candidate title.
    ///
    /// `programme_title` when we have one. Otherwise fall back to splitting
    /// `station_or_title`, because that field holds the resolver's play
    /// envelope title and its shape is TIMING-DEPENDENT: the resolver seeds
    /// the playing state with the ContentRef title, which on Tier 1 is the
    /// composed `"<programme> — <episode>"` string, and mpv's
    /// `media-title` event then overwrites it with the bare episode title. A
    /// reply that beats that event carries the compound form, a later one the
    /// bare form. Neither is the programme, so splitting on the em dash
    /// recovers the programme from a compound title and is a no-op for a bare
    /// one — the best a memory without `programme_title` can do.
    pub fn programme_label(&self) -> &str {
        match self.programme_title.as_deref() {
            Some(title) => title,
            None => match self.station_or_title.split_once(" \u{2014} ") {
                Some((programme, _episode)) => programme.trim(),
                None => &self.station_or_title,
            },
        }
    }
}

/// Per-provider memory of the most recent successful Spotify play. `None`
/// until Spotify plays this session; the sole basis for the "nothing
/// playing on Spotify" resume error. Not persisted. See
/// `provider-named-resume` design D1.
#[derive(Debug, Clone)]
pub struct LastSpotify {
    pub uri: String,
    pub kind: crate::spotify::ContextKind,
    pub name: String,
    /// Cold-replay seek target. `None` ⇒ a cold replay restarts the
    /// context from the top (warm Connect resume preserves position for
    /// the common case). See design Risks/Trade-offs.
    pub position_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NowPlayingState {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback_target: Option<String>,
}

impl ServerState {
    /// Swap the registry on a freshly-constructed `ServerState`. Only
    /// safe before the state is cloned into any handlers — uses
    /// `Arc::try_unwrap` and panics if any other reference exists.
    /// Used by integration tests that need a deterministic
    /// `FakeMrGreenClient` instead of the live API.
    pub fn with_waste_loader_registry(
        self: Arc<Self>,
        registry: Arc<StreamLoaderRegistry>,
    ) -> Arc<Self> {
        match Arc::try_unwrap(self) {
            Ok(mut state) => {
                state.waste_loader_registry = registry;
                Arc::new(state)
            }
            Err(_) => panic!(
                "ServerState already cloned — call with_waste_loader_registry before \
                 sharing the Arc"
            ),
        }
    }

    pub fn new(config: Config) -> Result<Arc<Self>> {
        Self::new_with_lights(config, None)
    }

    /// Construct with a pre-built `LightsRuntime`. Used by `run_server`
    /// which performs the async Hue discovery (load app_key, query
    /// bridge, resolve YAML names) before `ServerState::new` runs. Tests
    /// call `new(config)` which passes `None` and the `ControlLightsSkill`
    /// stays out of the registry.
    pub fn new_with_lights(
        config: Config,
        lights_runtime: Option<Arc<crate::skills::control_lights::runtime::LightsRuntime>>,
    ) -> Result<Arc<Self>> {
        let client = Client::builder().timeout(Duration::from_secs(5)).build()?;

        let tts_client = if config.tts_enabled {
            Some(Arc::new(tts::build_client(&config)))
        } else {
            None
        };

        let whatsapp_client = Arc::new(BridgeClient::new(config.whatsapp_bridge_url.clone()));

        let timer_service = Arc::new(TimerService::new(
            config.timer_state_path.clone(),
            Arc::new(SystemClock),
        ));
        // Defensive load: malformed file is logged + discarded, never crashes.
        timer_service.load_from_disk();

        let activation_writer = Arc::new(ActivationWriter::new(ActivationConfig {
            enabled: config.activations_enabled,
            dir: config.activations_dir.clone(),
            cap: config.activations_cap,
            max_wav_bytes: config.activations_max_wav_bytes,
        }));

        let preferences = Arc::new(Preferences::load_or_default(&config.preferences_path));

        let config = Arc::new(config);
        let satellite_client =
            Arc::new(SatelliteClient::new(&config).expect("building satellite http client"));
        let chime = Arc::new(ChimeCoordinator::new(
            config.clone(),
            satellite_client.clone(),
        ));
        let conversation = Conversation::new(chime.clone(), config.listen_watchdog_ms);

        let weather_client =
            Arc::new(WeatherClient::new().expect("building open-meteo weather client"));
        let geocoder = {
            let g = Geocoder::new(preferences.weather.geocode_country_bias.clone())
                .expect("building open-meteo geocoder");
            // Pre-seed with the household default so default-location
            // queries never incur a geocoder fetch. Cache key is the
            // lowercased trimmed name; we pass the configured name as the
            // canonical so prose reflects the operator's spelling
            // (e.g. "Küsnacht" rather than open-meteo's canonical).
            let loc = &preferences.weather.location;
            g.prime(&loc.name, loc.lat, loc.lon, loc.name.clone());
            Arc::new(g)
        };
        let voice_config = Arc::new(VoiceConfig::default());

        // Persistent ASR client. `AsrClient::new` parses the URL eagerly
        // but defers the TCP+HTTP/2 handshake to the first transcribe
        // call (tonic `Endpoint::connect_lazy`), so a temporarily-down
        // ASR server doesn't block orchestrator boot.
        let asr = Arc::new(AsrClient::new(config.asr_url.clone())?);

        // Spotify: load the refresh_token from `spotify_token_path`; if
        // the file is missing/malformed the client enters its degraded
        // state (and logs a warn) so the orchestrator still boots.
        // `SpotifySkill` maps the degraded state to the "not authorised"
        // spoken error.
        let spotify_client = Arc::new(SpotifyClient::from_token_file(
            config.spotify_token_path.clone(),
        ));
        // The restart-completion stamp shares the sentinel's bind-mounted
        // trigger directory (fixed filename, mirrored in the host oneshot
        // scripts) — no separate config knob or mount needed.
        let reclaim_stamp_path = config
            .reclaim_sentinel_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("/var/lib/radiobox/reclaim"))
            .join("librespot-restart.stamp");
        // The host oneshot scripts hardcode the stamp location; a relocated
        // sentinel dir (RADIOBOX_RECLAIM_SENTINEL_PATH) silently desyncs the
        // two and every recovery would time out — surface it at boot.
        if config.reclaim_enabled
            && reclaim_stamp_path
                != std::path::Path::new("/var/lib/radiobox/reclaim/librespot-restart.stamp")
        {
            tracing::warn!(
                target: "reclaim",
                stamp_path = %reclaim_stamp_path.display(),
                "derived restart-stamp path differs from the host scripts' \
                 /var/lib/radiobox/reclaim/librespot-restart.stamp — reclaim/drift \
                 recovery will never observe restart completion"
            );
        }
        let reclaim = Arc::new(crate::reclaim::ReclaimClient::new(
            crate::reclaim::ReclaimConfig {
                enabled: config.reclaim_enabled,
                sentinel_path: config.reclaim_sentinel_path.clone(),
                stamp_path: reclaim_stamp_path,
                timeout: Duration::from_millis(config.reclaim_timeout_ms),
                poll_interval: Duration::from_millis(config.reclaim_poll_interval_ms),
                cooldown: Duration::from_millis(config.reclaim_cooldown_ms),
            },
        ));
        let forcestop = Arc::new(crate::forcestop::ForceStopClient::new(
            crate::forcestop::ForceStopConfig {
                enabled: config.forcestop_enabled,
                sentinel_path: config.forcestop_sentinel_path.clone(),
                cooldown: Duration::from_millis(config.forcestop_cooldown_ms),
            },
        ));
        let current_provider = Arc::new(RwLock::new(Provider::Bbc));

        // Single skill registration site. Each skill's `manifest()`
        // declares its claim-precedence (`before`), picker membership,
        // and aggregator slot; the registry derives the dispatch list,
        // picker advertised set, and aggregator union from those
        // manifests. The aggregator-safety-net invariant
        // (picker_advertised → aggregator_order.is_some()) is enforced
        // at `build()`.
        //
        // Ordering rationale lives on each skill's `MANIFEST` static —
        // e.g. `NowPlayingSkill` declares `before: &["spotify"]` so
        // "what's playing on spotify" routes to now_playing and not
        // the Spotify keyword claim; `PlaybackControlSkill` declares
        // `before: &["bbc", "spotify"]` so anchored playback phrases
        // are claimed before BBC/Spotify keyword regexes can steal
        // them. The pinning tests in `skills/assembly_snapshot_tests.rs`
        // (`registry_dispatch_order_matches_pre_change_order`,
        // `registry_picker_advertised_set_matches_pre_change`,
        // `registry_aggregator_order_matches_pre_change`) keep those
        // orders honest.
        // Load the household waste-collection calendar for the current
        // year (per `add-waste-collection-skill`). Missing YAML → log a
        // warn and leave the schedule as `None`; the skill replies with
        // the freshness failure on every query rather than failing boot.
        let current_year =
            <chrono::DateTime<chrono::Local> as chrono::Datelike>::year(&chrono::Local::now());
        let waste_schedule = waste_schedule::load_for_year(current_year).map(Arc::new);
        if waste_schedule.is_none() {
            tracing::warn!(
                year = current_year,
                "no waste-collection schedule embedded for {current_year} — \
                 commit `crates/radiobox-orchestrator/data/waste/kuesnacht_{current_year}.yaml` \
                 (see docs/agents/waste-calendar-refresh.md)"
            );
        }
        // Per-stream loader registry: embedded YAML for municipal
        // streams, live Mr. Green API for `Stream::MrGreen`. Per
        // `feedback_bbc_calls_via_gluetun`, Mr. Green uses a plain
        // `reqwest::Client` (Swiss service, not subject to UK-egress
        // gating). If the reqwest builder fails (extremely unlikely —
        // it would mean missing TLS roots), we fall back to a
        // Mr-Green-less registry and log; the dispatch path then
        // renders the network-failure message for Mr. Green queries.
        let yaml_loader = EmbeddedYamlLoader::new(waste_schedule.clone());
        let waste_loader_registry = match ReqwestMrGreenClient::new() {
            Ok(client) => Arc::new(
                StreamLoaderRegistry::new(Box::new(yaml_loader))
                    .with_mr_green(Box::new(MrGreenApiLoader::new(client))),
            ),
            Err(err) => {
                tracing::warn!(error = %err, "failed to construct Mr. Green HTTP client — \
                                Mr. Green queries will return the network-failure message");
                Arc::new(StreamLoaderRegistry::new(Box::new(yaml_loader)))
            }
        };

        let mut registry_builder = SkillRegistry::builder()
            // Courtesy first: an exact-match closed phrase set ("thank you",
            // "thanks jarvis") that terminates the turn silently before any
            // other claim, the catalog probe, the picker or the aggregator.
            .skill(Box::new(crate::skills::CourtesySkill::new()))
            .skill(Box::new(NowPlayingSkill::new()))
            .skill(Box::new(PlaybackControlSkill::new()))
            .skill(Box::new(crate::skills::ZoneSwitchSkill::new()))
            .skill(Box::new(BbcSkill::new()))
            .skill(Box::new(SpotifySkill::new(
                spotify_client.clone(),
                current_provider.clone(),
            )))
            .skill(Box::new(ReclaimSpeakerSkill::new()))
            .skill(Box::new(StopEverythingSkill::new()))
            .skill(Box::new(TimerSkill::new()))
            .skill(Box::new(ShoppingListSkill::new()))
            .skill(Box::new(WeatherSkill::new()))
            .skill(Box::new(MathsSkill::new()))
            .skill(Box::new(WasteCollectionSkill::new()));
        if let Some(rt) = lights_runtime.as_ref() {
            registry_builder = registry_builder
                .skill(Box::new(crate::skills::ControlLightsSkill::new(rt.clone())));
        }
        // voice-help: assemble the catalog from the skills registered so
        // far (each contributes `help_fragment()`), THEN register the help
        // skill itself — its `help` tool schema derives the closed topic
        // enum from the catalog, so the help surface can never describe an
        // unregistered skill.
        let help_catalog = Arc::new(crate::skills::HelpCatalog::from_skills(
            registry_builder.skills(),
        ));
        registry_builder = registry_builder.skill(Box::new(crate::skills::HelpSkill::new(
            help_catalog.clone(),
        )));
        let registry = registry_builder.build();

        // The aggregator reads each registered skill's static
        // `system_prompt_fragment` + `tool_subset` from the registry,
        // in `aggregator_order`. SpotifySkill's contribution comes from
        // the *real* instance in the registry (carrying the real client
        // + provider Arcs) — no dummy `SpotifyClient::for_prompt_assembly`
        // needed, because the fragment and tool schemas don't touch the
        // client at assembly time.
        let llm_aggregate = LlmAggregate::from_registry(&registry);
        let aggregator_warm_prefix = Arc::new(llm_aggregate.warm_prefix());
        let fallthrough = LlmFallthroughSkill::new(llm_aggregate);
        use radiobox_voice::skill::Skill as _;
        let fallthrough_id = fallthrough.id();

        let mut router = SkillRouter::from_registry(registry, Box::new(fallthrough));
        if config.skill_picker_enabled {
            // Picker-advertised set is derived from the manifests —
            // skills with `picker_advertised: true` (today: bbc,
            // weather, timer, shopping-list, maths). Regex-only skills
            // (playback-control, now-playing, stop-everything) and the
            // claim-only Spotify skill stay out of the picker.
            //
            // Aggregator-safety-net invariant (codified in the
            // `skill-routing` spec): every picker-advertised skill
            // MUST have `aggregator_order: Some(_)`; the registry
            // panics at `build()` if not. Audio-only and
            // picker-failure paths can therefore always reach those
            // tools through the aggregator.
            let picker_cfg = PickerConfig {
                fallthrough_id,
                voice_config: VoiceConfig::default(),
                kind: config.skill_picker_kind,
                classifier_weights_path: Some(config.skill_picker_weights_path.clone()),
                confidence_threshold: config.skill_picker_confidence_threshold,
            };
            router = router.with_picker_from_registry(picker_cfg);
        }
        let skill_router = Arc::new(router);

        let whatsapp_inbound_lru_size = config.whatsapp_inbound_lru_size;
        // Read once: the reachability counter's threshold comes from the same
        // config the EQ applies use.
        let eq_config_for_state = crate::eq::EqConfig::from_env();

        Ok(Arc::new(Self {
            config,
            client,
            started_at: now_rfc3339(),
            version: env!("CARGO_PKG_VERSION"),
            health_cache: RwLock::new(HealthCache::default()),
            last_playback: RwLock::new(NowPlayingState {
                state: "idle".to_string(),
                ..NowPlayingState::default()
            }),
            tts_client,
            whatsapp_client,
            satellite_client,
            timer_service,
            chime,
            activation_writer,
            skill_router,
            help_catalog,
            preferences,
            weather_client,
            geocoder,
            voice_config,
            aggregator_warm_prefix,
            asr,
            spotify_client,
            reclaim,
            forcestop,
            current_provider,
            last_bbc: RwLock::new(None),
            last_spotify: RwLock::new(None),
            conversation,
            schedule_cache: Arc::new(RwLock::new(crate::schedule_cache::ScheduleCache::new())),
            whatsapp_inbound_lru: Mutex::new(DedupLru::new(whatsapp_inbound_lru_size)),
            inbound_last_seen_at: RwLock::new(None),
            waste_schedule,
            waste_loader_registry,
            lights_runtime,
            eq_config: eq_config_for_state.clone(),
            warmup_lead_in_enabled: std::sync::atomic::AtomicBool::new(
                std::env::var("RADIOBOX_WARMUP_LEAD_IN_ENABLED")
                    .map(|v| {
                        matches!(
                            v.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        )
                    })
                    .unwrap_or(false),
            ),
            warmup_skip_secs: std::sync::atomic::AtomicU64::new(
                std::env::var("RADIOBOX_WARMUP_SKIP_SECS")
                    .ok()
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0),
            ),
            warmup_last_signal: std::sync::Mutex::new(None),
            ranker_probe: Arc::new(crate::ranker_probe::RankerProbeState::default()),
            tool_call_probe: Arc::new(crate::ranker_probe::ToolCallProbeState::default()),
            a10_state: Arc::new(crate::eq::A10State::new(
                eq_config_for_state.unreachable_plays,
            )),
        }))
    }

    /// wake-speaker-warmup: record that the kitchen just produced spoken
    /// signal (canned or Piper reply), so a rapid follow-up non-wake turn
    /// inside the skip window doesn't re-warm an already-open gate.
    pub fn note_kitchen_signal(&self) {
        if let Ok(mut g) = self.warmup_last_signal.lock() {
            *g = Some(Instant::now());
        }
    }

    /// Runtime toggle for the non-wake warm-up lead-in (ops kill switch and
    /// test hook). See [`Self::should_warmup_lead_in`].
    pub fn set_warmup_lead_in_enabled(&self, enabled: bool) {
        self.warmup_lead_in_enabled
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    /// wake-speaker-warmup: should the current non-wake spoken reply carry a
    /// warm-up lead-in? True when the feature is enabled, nothing is playing
    /// now, and the kitchen has been idle past the configured skip window.
    pub async fn should_warmup_lead_in(&self) -> bool {
        use std::sync::atomic::Ordering;
        let enabled = self.warmup_lead_in_enabled.load(Ordering::Relaxed);
        if !enabled {
            return false;
        }
        let playing = matches!(
            self.conversation.intent().await,
            crate::conversation::PlaybackIntent::Playing
        );
        let skip_secs = self.warmup_skip_secs.load(Ordering::Relaxed);
        let last_signal = self.warmup_last_signal.lock().ok().and_then(|g| *g);
        warmup_should_lead_in(enabled, skip_secs, playing, last_signal, Instant::now())
    }

    /// Best-effort: switch the A10 speaker EQ to match the now-playing
    /// content profile (music vs speech). Applied unconditionally on every
    /// play — no dedupe against the previous classification — so the A10
    /// re-arms its EQ after a power-cycle (it ships EQ globally OFF) even
    /// when the content class hasn't changed since the last play.
    /// Fire-and-forget — the LinkPlay HTTP call runs on a spawned task and
    /// never blocks or fails the play path. See [`crate::eq`].
    pub async fn apply_content_eq(self: &Arc<Self>, profile: crate::eq::EqProfile) {
        if !self.eq_config.active() {
            return;
        }
        let state = self.clone();
        tokio::spawn(async move {
            // pipewire-airplay-zones §7: the A10 EQ only matters when the A10 is
            // the live speaker (kitchen zone). When content is on the living_room
            // (Onkyo over AirPlay), the A10 is silent — skip the EQ command. Fail
            // safe: if the zone can't be read, apply EQ as today (kitchen behaviour).
            // This zone gate is the only thing that can suppress a send: EQ is
            // otherwise applied on every play (no dedupe), so the next kitchen
            // play re-applies EQ for whatever is then playing.
            if matches!(
                crate::resolve::get_effective_zone(&state.config).await,
                Ok(Some(crate::resolve::Zone::LivingRoom))
            ) {
                tracing::debug!(target: "eq", "skipping A10 EQ: active zone is living_room");
                return;
            }
            // `apply_eq` builds its own TLS-permissive client (A10 cert is
            // self-signed); it does not use the shared orchestrator client.
            let _ =
                crate::eq::apply_eq_recording(&state.eq_config, &state.a10_state, profile).await;
        });
    }
}

pub async fn run_server(config: Config) -> Result<()> {
    let listen_addr = config.listen_addr()?;
    tracing::info!("radiobox server listening on {}", listen_addr);

    let lights_runtime = crate::skills::control_lights::init::init_lights_runtime(&config).await?;
    let state = ServerState::new_with_lights(config, lights_runtime)?;

    // Keep the Mac Studio inference services warm so the first command
    // after an idle gap isn't cold. Warms BOTH gemma (Ollama `/api/chat`
    // keep_alive) and the whisper ASR server, at startup and on a fixed
    // interval. The recurring tick is what heals a Mac Studio service
    // started *after* the orchestrator (Ollama is a manual GUI app with
    // no autostart) — boot-only warmup ran before the host was reachable
    // and left the model cold until the user's first turn paid for it.
    // Fire-and-forget — a failed/unreachable warm never delays the HTTP
    // listener or terminates the loop.
    tokio::spawn(warm_inference_services(
        state.voice_config.as_ref().clone(),
        state.asr.clone(),
        WARM_INTERVAL,
        Some(state.aggregator_warm_prefix.clone()),
    ));

    // Synthetic ranker-liveness probe. Slow, background, and cached: it runs
    // the REAL `rank_candidates` call on its own schedule so `/health` can
    // report whether the LLM ranker is actually alive without ever putting a
    // multi-second LLM call on the liveness-critical `/health` path. The
    // first probe is deliberately delayed so a cold start isn't competing
    // with the warm-up above and the resolver's browser launch.
    // See `crate::ranker_probe`.
    tokio::spawn(crate::ranker_probe::run_ranker_probe(
        state.voice_config.as_ref().clone(),
        state.ranker_probe.clone(),
        state.tool_call_probe.clone(),
        crate::ranker_probe::probe_initial_delay(),
        crate::ranker_probe::probe_interval(),
    ));

    // Spawn the 1Hz timer poller. Fire events trigger the chime coordinator
    // (voice-timers §4): duck radio → start chime on satellite → restore
    // radio when the chime ends.
    let (fire_tx, mut fire_rx) = mpsc::unbounded_channel::<TimerFireEvent>();
    let _poller = spawn_poller(state.timer_service.clone(), fire_tx);
    let chime = state.chime.clone();
    tokio::spawn(async move {
        while let Some(ev) = fire_rx.recv().await {
            tracing::info!(
                timer_id = %ev.timer.id,
                duration_secs = ev.timer.duration.as_secs(),
                "timer fired; firing chime"
            );
            chime.fire();
        }
    });

    let router = crate::http::router(state);
    let listener = tokio::net::TcpListener::bind(listen_addr).await?;
    axum::serve(listener, router).await?;
    Ok(())
}

/// Interval between background warm ticks.
///
/// `keep_alive: "24h"` means a once-resident model stays loaded for the
/// life of a household session, so the interval does NOT govern eviction —
/// it only bounds how quickly we *recover* after a Mac Studio inference
/// service (re)starts. Two minutes keeps the worst-case recovery window
/// well under a realistic gap between the Studio coming up and the user's
/// first morning command, while the per-tick traffic (one tiny chat ping
/// + one short silent transcribe over WireGuard) is negligible and a
/// no-op against an already-resident model. Confirmed empirically at
/// deploy (tasks 2.3 / 4.3).
const WARM_INTERVAL: Duration = Duration::from_secs(120);

/// Generous timeout for the ASR warm transcription. The cold first call
/// pays Metal-kernel compilation and can exceed the per-turn user timeout
/// (`RADIOBOX_ASR_TIMEOUT_MS`, ~1.5 s) — absorbing exactly that latency is
/// the point of warming, so the warm call gets plenty of room.
const WARM_ASR_TIMEOUT_MS: u64 = 30_000;

/// Background task that keeps the Mac Studio inference services warm.
///
/// Warms BOTH gemma (Ollama `/api/chat` with the configured `keep_alive`)
/// and the whisper ASR server (a throwaway silent transcription) at
/// startup and then every `interval`. Each tick is fully non-fatal: a
/// failed or unreachable warm is logged at warn and the loop continues —
/// it never blocks the HTTP listener or terminates.
///
/// Replaces the pre-change boot-only `prime_voice_model` spawn. The prior
/// `tighten-voice-turn-latency-budget` D3 removed a ping loop because
/// `keep_alive` keeps the model resident *between user turns*; the
/// recurring tick here exists for a *different* reason it did not cover —
/// recovering when a Mac Studio service starts after the orchestrator.
///
/// `pub` for the integration test in `tests/voice_model_warmup.rs`;
/// production callers go through `run_server`.
///
/// `prefix`: the aggregator's system prompt + tools. When given, the gemma
/// warm sends that prefix (`ollama::warmup_prefix`) rather than a bare
/// "ping", so the ~9.7k-token aggregator prompt stays in Ollama's prefix
/// cache between turns instead of cold-prefilling (~14 s on the M1 Max)
/// inside the intent deadline. `None` keeps the plain keep-alive warm.
pub async fn warm_inference_services(
    voice_cfg: VoiceConfig,
    asr: Arc<AsrClient>,
    interval: Duration,
    prefix: Option<Arc<radiobox_voice::ollama::WarmPrefix>>,
) {
    let mut ticker = tokio::time::interval(interval);
    // tokio's interval fires the first tick immediately, so warming runs
    // at startup before the first interval elapses.
    loop {
        ticker.tick().await;
        warm_once(&voice_cfg, &asr, prefix.as_deref()).await;
    }
}

/// One warm tick: gemma then ASR, each independently logged. Either
/// failing leaves the other attempted and never propagates.
async fn warm_once(
    voice_cfg: &VoiceConfig,
    asr: &AsrClient,
    prefix: Option<&radiobox_voice::ollama::WarmPrefix>,
) {
    let gemma = match prefix {
        Some(prefix) => radiobox_voice::ollama::warmup_prefix(voice_cfg, prefix).await,
        None => radiobox_voice::ollama::warmup(voice_cfg).await,
    };
    match gemma {
        Ok(()) => tracing::info!(
            model = %voice_cfg.model,
            keep_alive = %voice_cfg.keep_alive,
            "Ollama warmup complete"
        ),
        Err(error) => tracing::warn!(error = %error, "Ollama warmup failed"),
    }
    match asr.warmup(WARM_ASR_TIMEOUT_MS).await {
        Ok(()) => tracing::info!("ASR warmup complete"),
        Err(error) => tracing::warn!(error = %error, "ASR warmup failed"),
    }
}

pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("RFC3339 formatting should succeed")
}

#[cfg(test)]
mod warmup_tests {
    use super::warmup_should_lead_in;
    use std::time::{Duration, Instant};

    #[test]
    fn disabled_never_warms() {
        assert!(!warmup_should_lead_in(
            false,
            0,
            false,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn playing_now_never_warms() {
        // Content is on the speaker — the gate is already open.
        assert!(!warmup_should_lead_in(true, 0, true, None, Instant::now()));
    }

    #[test]
    fn enabled_idle_warms_by_default() {
        // skip=0 (default until re-arm time is measured): always warm on idle.
        assert!(warmup_should_lead_in(true, 0, false, None, Instant::now()));
    }

    #[test]
    fn recent_signal_inside_skip_window_does_not_warm() {
        let now = Instant::now();
        let last = now - Duration::from_secs(5);
        assert!(!warmup_should_lead_in(true, 30, false, Some(last), now));
    }

    #[test]
    fn old_signal_past_skip_window_warms() {
        let now = Instant::now();
        let last = now - Duration::from_secs(45);
        assert!(warmup_should_lead_in(true, 30, false, Some(last), now));
    }

    #[test]
    fn no_prior_signal_warms_even_with_skip_window() {
        assert!(warmup_should_lead_in(true, 30, false, None, Instant::now()));
    }
}
