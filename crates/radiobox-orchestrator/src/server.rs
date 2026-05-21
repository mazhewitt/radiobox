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
use crate::playback_intent::PlaybackIntent;
use crate::preferences::Preferences;
use crate::skills::{
    BbcSkill, LlmFallthroughSkill, MathsSkill, NowPlayingSkill, PickerConfig, PlaybackControlSkill,
    ShoppingListSkill, SkillRouter, SpotifySkill, StopEverythingSkill, TimerSkill, WeatherSkill,
};
use crate::spotify::{Provider, SpotifyClient};
use crate::timer::{spawn_poller, SystemClock, TimerFireEvent, TimerService};
use crate::tts::{self, TtsClient};
use crate::weather_client::WeatherClient;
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
    pub timer_service: Arc<TimerService>,
    pub chime: Arc<ChimeCoordinator>,
    pub activation_writer: Arc<ActivationWriter>,
    pub skill_router: Arc<SkillRouter>,
    pub preferences: Arc<Preferences>,
    pub weather_client: Arc<WeatherClient>,
    pub voice_config: Arc<VoiceConfig>,
    /// Persistent ASR gRPC client. Constructed once from `config.asr_url`
    /// at boot so every `/listen` reuses one `tonic::transport::Channel`
    /// instead of opening a fresh TCP+HTTP/2 connection per call.
    pub asr: Arc<AsrClient>,
    /// Spotify Web API client. Constructed unconditionally at boot;
    /// if the token file is missing/malformed it enters its degraded
    /// state and `SpotifySkill` returns the spoken "not authorised"
    /// error instead of crashing the orchestrator.
    pub spotify_client: Arc<SpotifyClient>,
    /// Which content provider most recently took ownership of
    /// playback (`Bbc` or `Spotify`). Read by `playback_control` and
    /// `now_playing` to route to the right backend. Written only by
    /// successful content-provider dispatches — never by pause/stop.
    /// See `openspec/changes/add-spotify-playback/design.md` D1.
    pub current_provider: Arc<RwLock<Provider>>,
    /// Orchestrator's view of "what should we do at end-of-listen?".
    /// Replaces the per-skill `should_unpause_after: bool` policy with a
    /// single state machine. See
    /// `openspec/changes/playback-intent-state-machine/design.md` D1.
    pub playback_intent: RwLock<PlaybackIntent>,
    /// Token of the listen window currently in flight. Minted on
    /// `/listening/start`, cleared by whichever end path runs first
    /// (`/listen`, `/listening/cancel`, or the watchdog). Used to make
    /// `end_listen` idempotent and to ignore stale watchdog firings. See
    /// `openspec/changes/playback-intent-state-machine/design.md` D4.
    pub current_listen_token: RwLock<Option<u64>>,
    /// Monotonic counter feeding `current_listen_token`. Atomically
    /// incremented on every `/listening/start`.
    pub listen_token_counter: std::sync::atomic::AtomicU64,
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
    pub fn new(config: Config) -> Result<Arc<Self>> {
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
        let chime = Arc::new(ChimeCoordinator::new(config.clone()));

        let weather_client =
            Arc::new(WeatherClient::new().expect("building open-meteo weather client"));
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
        let current_provider = Arc::new(RwLock::new(Provider::Bbc));

        // Skills router. Registration order is the policy:
        // - StopEverythingSkill first so "stop everything" never gets
        //   shadowed by "stop" matching playback or "stop the timer".
        // - Closed-vocab regex skills next (Timer, PlaybackControl,
        //   NowPlaying, ShoppingList, Bbc live-station fast path).
        // - WeatherSkill last among closed-vocab — it has no regex claim
        //   (`try_dispatch` always returns `None`), it's registered so
        //   the LLM aggregator picks up its prompt fragment + tool schema.
        // - LlmFallthroughSkill is the fallthrough: pre-assembles its
        //   prompt + tool list from the registered skills (in aggregation
        //   order — see `build_llm_aggregate`) and dispatches whatever
        //   tool the model picks.
        //
        // Aggregation order mirrors today's `SYSTEM_PROMPT` section order
        // (BBC → PlaybackControl → NowPlaying → ShoppingList → Timer →
        // StopEverything → Weather) so the assembled prompt matches the
        // pre-S2.5 baseline up to bullet-grouping. The snapshot test
        // `assembled_prompt_matches_pre_s25_baseline` enforces it.
        // The aggregator always contains every skill (including weather),
        // regardless of the picker flag. With the picker on, the picker
        // preempts the aggregator for picker-routable text utterances
        // and routes weather to its scoped LLM call. Audio-only and
        // picker-invalid-response paths fall through to the aggregator,
        // which still needs weather as a safety net (see comment on
        // `build_llm_aggregate`).
        let llm_aggregate = crate::skills::build_llm_aggregate();

        let skill_list: Vec<
            Box<dyn radiobox_voice::skill::Skill<crate::skills::OrchestratorContext>>,
        > = vec![
            // NowPlayingSkill registered FIRST so "what's playing on
            // <provider>" routes to now_playing (which has its own
            // provider-aware branch) rather than being stolen by the
            // Spotify keyword claim on the trailing "spotify" /
            // "playlist" / etc. (UTM 2026-05-15: "what's playing on
            // spotify?" used to claim SpotifySkill and try to play
            // an empty-query search — validation error.)
            Box::new(NowPlayingSkill::new()),
            // PlaybackControlSkill registered BEFORE BbcSkill and
            // SpotifySkill so that `^`-`$` anchored playback phrases
            // ("restart the track", "previous track", "play it again")
            // are claimed here before SpotifySkill's exhaustive keyword
            // regex `\b(track|artist|…)\b` can steal them. All
            // PLAYBACK_PATTERNS are fully anchored, so moving this skill
            // earlier cannot accidentally claim content-provider
            // utterances.
            Box::new(PlaybackControlSkill::new()),
            // BbcSkill registered BEFORE SpotifySkill so its `\bbbc\b`
            // keyword claim takes precedence: an utterance like
            // "play that BBC track about climate" routes to BBC, not
            // Spotify, even though the Spotify keyword regex also
            // matches `track`. BbcSkill's station-phrasing fast path
            // (e.g. "play radio 4") is unaffected — same priority as
            // before, just with the new fallback claim added.
            Box::new(BbcSkill::new()),
            // SpotifySkill claims regex-exhaustively on
            // `\b(spotify|album|track|artist|playlist)\b` and is NOT
            // advertised to the picker / aggregator (per the
            // skill-routing spec delta in `add-spotify-playback`).
            Box::new(SpotifySkill::new(
                spotify_client.clone(),
                current_provider.clone(),
            )),
            Box::new(StopEverythingSkill::new()),
            Box::new(TimerSkill::new()),
            Box::new(ShoppingListSkill::new()),
            Box::new(WeatherSkill::new()),
            // MathsSkill: claim=None, try_dispatch=None; registered so
            // skill_by_id("maths") resolves when the picker routes here.
            Box::new(MathsSkill::new()),
        ];
        let fallthrough = LlmFallthroughSkill::new(llm_aggregate);
        // Bring the Skill trait into local scope so we can call `.id()`
        // without re-exporting it across the orchestrator surface.
        use radiobox_voice::skill::Skill as _;
        let fallthrough_id = fallthrough.id();

        let mut router = SkillRouter::new(skill_list, Box::new(fallthrough));
        if config.skill_picker_enabled {
            // Picker-advertised set = the four LLM-using skills:
            // weather, bbc, timer, shopping_list. S3.6 matrix shipped
            // this set with one known-regression override: BBC scoped
            // costs one corpus utterance ("Play Six Music album" →
            // `play_live_radio` instead of `play_audio`) but cuts
            // open-vocab BBC latency 52% (9.05 s aggregator → 4.34 s
            // scoped) across 15+ corpus rows. The latency win on the
            // common path outweighs one narrow edge case; the failure
            // is tracked in `.scratch/bbc-scoped-prefers-station-over-
            // album-name/` and the fix lives in BBC's scoped prompt
            // (few-shot anchor) or claim regex (widen to recognise
            // "play <station> <suffix>" patterns).
            //
            // Regex-only skills (playback_control, now_playing,
            // stop_everything) stay out of the picker and continue to
            // claim via their own `try_dispatch`.
            //
            // Aggregator-safety-net invariant (codified in the
            // `skill-routing` spec): the aggregator MUST retain every
            // picker-advertised skill's tools so audio-only and
            // picker-failure paths still reach them.
            let scoped_skills: Vec<
                Box<dyn radiobox_voice::skill::Skill<crate::skills::OrchestratorContext>>,
            > = vec![
                Box::new(WeatherSkill::new()),
                Box::new(BbcSkill::new()),
                Box::new(TimerSkill::new()),
                Box::new(ShoppingListSkill::new()),
                Box::new(MathsSkill::new()),
            ];
            let picker_cfg = PickerConfig {
                fallthrough_id,
                voice_config: VoiceConfig::default(),
                kind: config.skill_picker_kind,
                classifier_weights_path: Some(config.skill_picker_weights_path.clone()),
                confidence_threshold: config.skill_picker_confidence_threshold,
            };
            router = router.with_picker(&scoped_skills, picker_cfg);
        }
        let skill_router = Arc::new(router);

        let whatsapp_inbound_lru_size = config.whatsapp_inbound_lru_size;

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
            timer_service,
            chime,
            activation_writer,
            skill_router,
            preferences,
            weather_client,
            voice_config,
            asr,
            spotify_client,
            current_provider,
            playback_intent: RwLock::new(PlaybackIntent::Idle),
            current_listen_token: RwLock::new(None),
            listen_token_counter: std::sync::atomic::AtomicU64::new(0),
            schedule_cache: Arc::new(RwLock::new(crate::schedule_cache::ScheduleCache::new())),
            whatsapp_inbound_lru: Mutex::new(DedupLru::new(whatsapp_inbound_lru_size)),
            inbound_last_seen_at: RwLock::new(None),
        }))
    }
}

pub async fn run_server(config: Config) -> Result<()> {
    let listen_addr = config.listen_addr()?;
    tracing::info!("radiobox server listening on {}", listen_addr);

    let state = ServerState::new(config)?;

    // Prime Ollama so the first voice turn isn't cold. The native
    // `/api/chat` endpoint honours the per-request `keep_alive` field
    // (the OpenAI-compat shim silently dropped it, which is why the
    // pre-change build needed a 3-minute ping loop), so one warmup
    // here is sufficient. Fire-and-forget — if Ollama is unreachable
    // at boot we don't want to delay opening the HTTP listener.
    tokio::spawn(prime_voice_model(state.voice_config.as_ref().clone()));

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

/// Background task that primes the Ollama voice model via a single
/// `/api/chat` warmup. Replaces the pre-change 3-minute keep-alive ping
/// loop — see `tighten-voice-turn-latency-budget` design D3.
///
/// `pub` for the integration test in `tests/voice_model_warmup.rs`;
/// production callers go through `run_server`.
pub async fn prime_voice_model(voice_cfg: VoiceConfig) {
    match radiobox_voice::ollama::warmup(&voice_cfg).await {
        Ok(()) => tracing::info!(
            model = %voice_cfg.model,
            keep_alive = %voice_cfg.keep_alive,
            "Ollama warmup complete"
        ),
        Err(error) => tracing::warn!(error = %error, "Ollama warmup failed"),
    }
}

pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("RFC3339 formatting should succeed")
}
