use anyhow::{bail, Result};
use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::PathBuf;

use crate::skills::PickerKind;

mod shelly_credentials;
pub(crate) use shelly_credentials::shelly_credentials_from_env;
pub use shelly_credentials::ShellyCredentials;

#[derive(Debug, Clone)]
pub struct Config {
    pub http_listen: String,
    pub resolver_url: String,
    pub socks_proxy: Option<String>,
    pub vm_ssh: Option<String>,
    pub dry_run: bool,
    pub tts_url: String,
    pub tts_enabled: bool,
    pub tts_timeout_secs: u64,
    pub whatsapp_bridge_url: String,
    /// Per-host JID for the shopping-list group. Empty if unset — the
    /// `add_to_shopping_list` handler returns a typed validation error in
    /// that case, surfaced via spoken TTS.
    pub shopping_list_group_jid: String,
    /// Host sentinel written by `radiobox-whatsapp-paired-check.sh` when the
    /// bridge's store has 0 linked devices (logged out). Present on a
    /// bridge-Unreachable failure → speak the re-pair notice instead of the
    /// generic can't-reach reply. Env `RADIOBOX_WHATSAPP_UNPAIRED_SENTINEL`,
    /// default `/var/lib/radiobox/whatsapp-state/unpaired`.
    pub whatsapp_unpaired_sentinel: PathBuf,
    /// Per-host JID for the dedicated Jarvis WhatsApp control group.
    /// Empty if unset → `POST /whatsapp/inbound` drops every webhook with
    /// reason `control_jid_unset`. See `add-whatsapp-control` design D3.
    pub control_group_jid: String,
    /// Cap on the in-memory dedup LRU keyed on `message_id` for
    /// `POST /whatsapp/inbound`. Default 256.
    pub whatsapp_inbound_lru_size: usize,
    /// JSON file used to persist single-timer state across orchestrator
    /// restarts. See `voice-timers/design.md` Decision 2.
    pub timer_state_path: PathBuf,
    /// Base URL of the satellite (wakeword) container's loopback HTTP
    /// server (default `http://127.0.0.1:8081`). Used by the timer-chime
    /// trigger to reach the satellite's `/chime/start` endpoint.
    pub satellite_url: String,
    /// WAV file (filename only — resolved relative to `RADIOBOX_CHIME_DIR`
    /// inside the satellite image, default `/usr/share/radiobox/chimes/`)
    /// played when a timer fires. Operator-overridable via env.
    pub chime_file: String,
    /// Master kill-switch for the voice-timers feature. When false, all
    /// timer tool calls (start/cancel/pause/resume/extend/query/
    /// stop_everything) return a structured "feature_disabled" error
    /// instead of mutating timer state — useful for emergency disable
    /// without redeploying. Default true. See `voice-timers/tasks.md` 8.2.
    pub timers_enabled: bool,
    /// Origin of the ASR gRPC server, e.g. `http://192.168.1.234:8645`.
    pub asr_url: String,
    /// Bound on the ASR gRPC call (connect + transcription). On timeout we
    /// fall back per [`Self::asr_fallback`].
    pub asr_timeout_ms: u64,
    /// What to do when ASR fails (timeout, unreachable, server error) or
    /// when the regex pre-parser doesn't match.
    pub asr_fallback: AsrFallback,
    /// Master switch for the activations buffer (rolling on-disk capture
    /// of `/listen` audio + ASR + intent + outcome). See
    /// `openspec/changes/activations-buffer/`. Default `true`; flip to
    /// `false` per host with `RADIOBOX_ACTIVATIONS_ENABLED=false`.
    pub activations_enabled: bool,
    /// Directory the writer persists records to. Default
    /// `/var/lib/radiobox/activations` (Quadlet-mounted named volume).
    pub activations_dir: PathBuf,
    /// FIFO cap on the number of stems retained on disk.
    pub activations_cap: usize,
    /// Drop any record whose WAV exceeds this many bytes (default
    /// 400 000 ≈ 12.5 s of 16 kHz mono 16-bit PCM). Prevents a stuck
    /// mic from filling local disk.
    pub activations_max_wav_bytes: usize,
    /// Regex (case-insensitive, anchored at start) used by `/listen` with
    /// `source=wakeword` to strip the wake phrase from the ASR transcript
    /// before LLM invocation. Override via `RADIOBOX_WAKE_PHRASE_STRIP_REGEX`.
    /// See `unified-barge-in` change, `speech-understanding` spec.
    pub wake_phrase_strip_regex: String,
    /// JSON file with user preferences (e.g. default weather location).
    /// Loaded once at startup via [`crate::preferences::Preferences::load_or_default`];
    /// missing/malformed files fall back to defaults without crashing.
    /// Override via `RADIOBOX_PREFERENCES_PATH`.
    pub preferences_path: PathBuf,
    /// When true, unclaimed utterances flow through the skill-picker
    /// before reaching the aggregator. Default `false` — off keeps the
    /// pure-aggregator path. Override via `RADIOBOX_SKILL_PICKER`.
    pub skill_picker_enabled: bool,
    /// Which picker mechanism to use when the picker is enabled. See
    /// [`PickerKind`]. Override via `RADIOBOX_SKILL_PICKER_KIND`
    /// (`llm | classifier | hybrid`). Default `hybrid` once the
    /// classifier ships; `llm` until then.
    pub skill_picker_kind: PickerKind,
    /// Path to the classifier weights JSON. Override via
    /// `RADIOBOX_SKILL_PICKER_WEIGHTS`. Defaults to
    /// `/var/lib/radiobox/picker_weights.json`; absent file degrades to
    /// LLM picker at boot.
    pub skill_picker_weights_path: PathBuf,
    /// Confidence threshold for the classifier's top prediction. Below
    /// this, `classifier` mode falls through and `hybrid` mode falls
    /// back to the LLM picker. Override via
    /// `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD`. Default 0.7.
    pub skill_picker_confidence_threshold: f32,
    /// Minimum `wake_confidence` for a wakeword turn that produces no route
    /// (no closed-vocab skill claimed it and the LLM aggregator picked no
    /// tool) to receive the spoken capability-teaching backstop
    /// (`radiobox_common::help_topics::no_route_teaching()`).
    /// Below this, accidental low-confidence wakes stay silent. Absent
    /// confidence fails open (speaks). Override via
    /// `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`. Default 0.80.
    pub no_route_wake_confidence: f32,
    /// JSON file holding the Spotify refresh_token (written by
    /// `make spotify-auth`, scp'd to the orchestrator host). When
    /// absent or malformed the SpotifyClient enters its degraded state
    /// and `SpotifySkill` returns the "not authorised" spoken error.
    /// Override via `RADIOBOX_SPOTIFY_TOKEN_PATH`. Default
    /// `/var/lib/radiobox/spotify-token.json`.
    pub spotify_token_path: PathBuf,
    /// YAML file declaring lighting zones for the `control_lights` skill.
    /// Absent file → no zones, skill never claims. See
    /// `crates/radiobox-orchestrator/src/skills/control_lights/config.rs`
    /// for the schema. Override via `RADIOBOX_LIGHTS_CONFIG_PATH`.
    /// Default `/var/lib/radiobox/lights.yaml`.
    pub lights_config_path: PathBuf,
    /// JSON file holding the Hue Bridge application key (written by
    /// `make pair-hue`). Mirrors the Spotify-token mount. Absent/unparseable
    /// file → Hue zones are skipped and lighting runs degraded (other
    /// backends unaffected); the orchestrator still boots. Override via
    /// `RADIOBOX_HUE_APP_KEY_PATH`. Default `/var/lib/radiobox/hue-app-key.json`.
    pub hue_app_key_path: PathBuf,
    /// On-disk cache of `name → grouped_light` UUIDs discovered from
    /// the Hue Bridge at startup. Used to start successfully when the
    /// Bridge is briefly unreachable. Override via
    /// `RADIOBOX_HUE_GROUPS_CACHE_PATH`. Default
    /// `/var/lib/radiobox/hue-groups.json`.
    pub hue_groups_cache_path: PathBuf,
    /// HTTP Basic credentials sent on every Shelly Gen1 relay request
    /// (one pair for all relays). Read from `RADIOBOX_SHELLY_USERNAME` /
    /// `RADIOBOX_SHELLY_PASSWORD`; both must be set, otherwise `None`
    /// (no `Authorization` header). See `.scratch/shelly-basic-auth/01`.
    pub shelly_credentials: Option<ShellyCredentials>,
    /// Watchdog duration (ms) for the `/listening/start` → end-of-listen
    /// timeout. If neither `/listen` nor `/listening/cancel` arrives
    /// within this window, the watchdog fires and ends the listen
    /// window. Override via `RADIOBOX_LISTEN_WATCHDOG_MS`. Default
    /// 20000. See `openspec/changes/playback-intent-state-machine/
    /// design.md` D3.
    pub listen_watchdog_ms: u64,
    /// Master kill-switch for the Spotify-speaker reclaim feature. When
    /// false, a user-initiated Spotify play that hits `DeviceNotFound` and
    /// the explicit reclaim voice command both fall straight through to the
    /// spoken offline error instead of signalling the host trigger. Default
    /// `true`; disable per host with `RADIOBOX_RECLAIM_ENABLED=false`. See
    /// `reclaim-kitchen-spotify-speaker`.
    pub reclaim_enabled: bool,
    /// Sentinel file the orchestrator writes to ask the host trigger to
    /// restore the kitchen librespot credentials and restart librespot. Lives
    /// in a directory bind-mounted into the orchestrator container and watched
    /// by `radiobox-librespot-reclaim.path` on the host. Override via
    /// `RADIOBOX_RECLAIM_SENTINEL_PATH`. Default
    /// `/var/lib/radiobox/reclaim/reclaim.request`.
    pub reclaim_sentinel_path: PathBuf,
    /// Upper bound (ms) on the wait for `Radiobox` to re-register after a
    /// reclaim restart. Measured on the Pi (tasks.md 1.3) at ≈11s for the
    /// librespot restart+auth; 20000 leaves margin for the Web API device-list
    /// entry. Override via `RADIOBOX_RECLAIM_TIMEOUT_MS`. Default 20000.
    pub reclaim_timeout_ms: u64,
    /// Spacing (ms) between device-presence probes during the reclaim wait.
    /// Override via `RADIOBOX_RECLAIM_POLL_INTERVAL_MS`. Default 750.
    pub reclaim_poll_interval_ms: u64,
    /// Minimum spacing (ms) between reclaim sentinel writes from the
    /// orchestrator, so an auto-reclaim retry loop can't storm the host
    /// trigger. The host oneshot keeps its own cooldown backstop. Override via
    /// `RADIOBOX_RECLAIM_COOLDOWN_MS`. Default 30000.
    pub reclaim_cooldown_ms: u64,
    /// Upper bound (ms) on the wait for a librespot `playing` event after an
    /// auto-resume transfer, before one resume retry is issued. A 2xx/403
    /// transfer only means Spotify *accepted* it; playback is confirmed by the
    /// `playing` event the device emits (a silent `paused` restore was the
    /// 2026-11-04 false-`ok`, `librespot-connect-session-drift/02`). Override
    /// via `RADIOBOX_AUTORESUME_CONFIRM_TIMEOUT_MS`. Default 5000.
    pub autoresume_confirm_timeout_ms: u64,
    /// Master kill-switch for the degraded force-stop fallback. When false, a
    /// user-initiated Spotify stop/pause that finds the Spotify Web API client
    /// `Degraded` falls through to the existing spoken authorisation error
    /// instead of signalling the host force-stop trigger. Default `true`;
    /// disable per host with `RADIOBOX_FORCESTOP_ENABLED=false`. See
    /// `stop-speaker-when-spotify-degraded`.
    pub forcestop_enabled: bool,
    /// Sentinel file the orchestrator writes to ask the host trigger to restart
    /// librespot (restart-only — NO credential restore, unlike reclaim). Lives
    /// in the directory already bind-mounted for reclaim, with a distinct
    /// filename so the reclaim `.path` (which watches `reclaim.request`) cannot
    /// cross-trigger. Override via `RADIOBOX_FORCESTOP_SENTINEL_PATH`. Default
    /// `/var/lib/radiobox/reclaim/forcestop.request`.
    pub forcestop_sentinel_path: PathBuf,
    /// Minimum spacing (ms) between force-stop sentinel writes from the
    /// orchestrator, so a user mashing "stop" can't storm the librespot
    /// restart. The host oneshot keeps its own cooldown backstop. Override via
    /// `RADIOBOX_FORCESTOP_COOLDOWN_MS`. Default 30000.
    pub forcestop_cooldown_ms: u64,
    /// Subsystem settings (EQ, ranking, warm-up, Ollama/Open-Meteo/Spotify
    /// endpoints, ranker-probe cadence). See [`subsystems`].
    pub subsystems: SubsystemConfig,
}

/// Fallback strategy when ASR fails (timeout, unreachable, server error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrFallback {
    /// Send a placeholder text to gemma. Retained as an opt-in for tests
    /// where ASR isn't actually up but the LLM path should still run.
    GemmaText,
    /// Return 503 to the satellite. Default — surfaces ASR failure as an
    /// error TTS response. Use `gemma_text` to keep the LLM path in tests.
    Error,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let http_listen =
            std::env::var("RADIOBOX_HTTP_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        validate_listen_addr(&http_listen)?;

        let resolver_url = std::env::var("RADIOBOX_RESOLVER_URL")
            .or_else(|_| std::env::var("RESOLVER_URL"))
            .or_else(|_| {
                let res = std::env::var("VM_SERVICE_URL");
                if res.is_ok() {
                    eprintln!("Warning: VM_SERVICE_URL is deprecated. Use RESOLVER_URL instead.");
                }
                res
            })
            .unwrap_or_else(|_| "http://127.0.0.1:3000".to_string());

        let socks_proxy = std::env::var("SOCKS_PROXY").ok();
        let vm_ssh = std::env::var("VM_SSH").ok();

        // TTS configuration
        let tts_url = std::env::var("RADIOBOX_TTS_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8091".to_string());
        let tts_enabled = std::env::var("RADIOBOX_TTS_ENABLED")
            .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        let tts_timeout_secs = std::env::var("RADIOBOX_TTS_TIMEOUT_SECS")
            .map(|v| v.parse().unwrap_or(10))
            .unwrap_or(10); // Conservative default timeout

        // RADIOBOX_PLAYBACK_TARGET is removed — reject it if set
        if let Ok(old_target) = std::env::var("RADIOBOX_PLAYBACK_TARGET") {
            bail!(
                "RADIOBOX_PLAYBACK_TARGET='{old_target}' is no longer supported. \
                 The orchestrator now delegates all playback to the resolver. \
                 Use RADIOBOX_DRY_RUN=true for CI tests."
            );
        }

        let dry_run = std::env::var("RADIOBOX_DRY_RUN")
            .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        if socks_proxy.is_none() {
            tracing::warn!("SOCKS_PROXY not set — on-demand Tier 2 and proxy-backed playback checks may be unavailable");
        }

        let whatsapp_bridge_url = std::env::var("RADIOBOX_WHATSAPP_BRIDGE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8092".to_string());

        // Misconfig surfaces on first send (bridge has no HTTP list_chats —
        // see design.md D6). We just log the value here so operators see it
        // in the journal; an empty value is a typed validation error per call.
        let shopping_list_group_jid =
            std::env::var("RADIOBOX_SHOPPING_LIST_GROUP_JID").unwrap_or_default();
        if shopping_list_group_jid.is_empty() {
            tracing::warn!(
                "RADIOBOX_SHOPPING_LIST_GROUP_JID is empty — add_to_shopping_list calls will fail \
                 with validation errors until a per-host JID is configured"
            );
        } else {
            tracing::info!(
                jid = %shopping_list_group_jid,
                "shopping-list group JID configured"
            );
        }

        let whatsapp_unpaired_sentinel = std::env::var("RADIOBOX_WHATSAPP_UNPAIRED_SENTINEL")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/whatsapp-state/unpaired"));

        // Per-host control-group JID for inbound WhatsApp commands. Empty
        // means inbound dispatch is disabled — `POST /whatsapp/inbound` will
        // drop every webhook (200 OK, reason `control_jid_unset`) until set.
        let control_group_jid = std::env::var("RADIOBOX_CONTROL_GROUP_JID").unwrap_or_default();
        if control_group_jid.is_empty() {
            tracing::warn!(
                "RADIOBOX_CONTROL_GROUP_JID is empty — inbound WhatsApp commands will be \
                 dropped (reason: control_jid_unset) until a per-host JID is configured"
            );
        } else {
            tracing::info!(
                jid = %control_group_jid,
                "WhatsApp control group JID configured"
            );
        }

        let whatsapp_inbound_lru_size = match std::env::var("RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE") {
            Err(_) => 256,
            Ok(raw) => match raw.trim().parse::<usize>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE='{raw}' is not a positive integer"),
            },
        };

        let timer_state_path = std::env::var("RADIOBOX_TIMER_STATE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/timer.json"));

        let satellite_url = std::env::var("RADIOBOX_SATELLITE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8081".to_string());

        let chime_file =
            std::env::var("RADIOBOX_CHIME_FILE").unwrap_or_else(|_| "timer-fire.wav".to_string());

        // voice-timers §8.2 — emergency disable. Defaults to enabled;
        // set to "0"/"false"/"no" to short-circuit all timer tool calls.
        let timers_enabled = std::env::var("RADIOBOX_TIMERS_ENABLED")
            .map(|v| {
                !matches!(
                    v.trim().to_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        if !timers_enabled {
            tracing::warn!(
                "RADIOBOX_TIMERS_ENABLED=false — all timer tool calls will return \
                 feature_disabled until re-enabled"
            );
        }

        let asr_url = match std::env::var("RADIOBOX_ASR_URL") {
            Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
            _ => bail!(
                "RADIOBOX_ASR_URL is required (ASR is now mandatory; set this to the ASR \
                 server's gRPC endpoint, e.g. http://<studio-lan-ip>:8645)"
            ),
        };
        // Keep this in step with `radiobox_asr_timeout_ms` in
        // deploy/ansible/inventory/group_vars/all.yml, which is the single
        // source of truth for deployed hosts. This fallback only applies when
        // the env var is absent (local runs, tests) — it read 500 ms long after
        // deployed hosts had moved to 1500 then 3000, so an unset var silently
        // ran a deadline every real turn would blow.
        let asr_timeout_ms = std::env::var("RADIOBOX_ASR_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(3000);
        let asr_fallback = match std::env::var("RADIOBOX_ASR_FALLBACK")
            .unwrap_or_default()
            .trim()
            .to_lowercase()
            .as_str()
        {
            "" => AsrFallback::Error,
            "gemma_audio" => bail!(
                "RADIOBOX_ASR_FALLBACK='gemma_audio' is no longer supported; \
                 use 'gemma_text' (run LLM with placeholder text) or 'error' (return 503)"
            ),
            "gemma_text" => AsrFallback::GemmaText,
            "error" => AsrFallback::Error,
            other => bail!(
                "RADIOBOX_ASR_FALLBACK='{other}' is not recognised (expected one of: \
                 gemma_text, error)"
            ),
        };
        tracing::info!(
            url = %asr_url,
            timeout_ms = asr_timeout_ms,
            fallback = ?asr_fallback,
            "ASR enabled"
        );

        let activations_enabled = std::env::var("RADIOBOX_ACTIVATIONS_ENABLED")
            .map(|v| {
                !matches!(
                    v.trim().to_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        let activations_dir = std::env::var("RADIOBOX_ACTIVATIONS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/activations"));
        let activations_cap = match std::env::var("RADIOBOX_ACTIVATIONS_CAP") {
            Err(_) => 100,
            Ok(raw) => match raw.trim().parse::<usize>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_ACTIVATIONS_CAP='{raw}' is not a positive integer"),
            },
        };
        let activations_max_wav_bytes = match std::env::var("RADIOBOX_ACTIVATIONS_MAX_WAV_BYTES") {
            Err(_) => 400_000,
            Ok(raw) => match raw.trim().parse::<usize>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_ACTIVATIONS_MAX_WAV_BYTES='{raw}' is not a positive integer"),
            },
        };
        if activations_enabled {
            tracing::info!(
                dir = %activations_dir.display(),
                cap = activations_cap,
                max_wav_bytes = activations_max_wav_bytes,
                "activations buffer enabled"
            );
        } else {
            tracing::info!("activations buffer disabled");
        }

        // Live UTM evidence (2026-05-12) showed Whisper-base.en producing noisy
        // wake-phrase transcripts: "- hey, jarvis." (leading dialogue dash),
        // "hey, java stong" (jarvis→java), repeated phrases. Heuristic per
        // user direction: treat ANY word starting with `j` after a "hey," (or
        // common mis-transcription of "hey") as the wake word. Wide net OK
        // because `source=wakeword` already means the satellite detector
        // fired; the first j-token after "hey" is the wake phrase by
        // construction. False positives (e.g. "hey jasmine") are bounded by
        // the wake-source gate.
        let wake_phrase_strip_regex = std::env::var("RADIOBOX_WAKE_PHRASE_STRIP_REGEX")
            .unwrap_or_else(|_| {
                // Primary: "hey/hi/ok"-prefixed j-word (covers
                // jarvis, java, javid, jevis, jarbis, jerves — any
                // Whisper mis-hearing of "jarvis").
                // Fallback (after `|`): bare leading j-word with a
                // trailing separator — Whisper sometimes drops the
                // "hey" entirely and emits transcripts like
                // "java stop." We're already on the source=wakeword
                // path so a leading j-word is overwhelmingly the wake
                // phrase, not real content.
                // Third branch: "now this is" — Whisper-base.en
                // mishearing of "Jarvis," observed on UTM 2026-05-22.
                // Only the exact 3-word phrase strips; "now playing"
                // / "now then" / etc. fall through unchanged.
                r"(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+|^\s*-?\s*j\w+[,.!?\s\-]+|^\s*-?\s*now\s+this\s+is[,.!?\s\-]+"
                    .to_string()
            });

        let preferences_path = std::env::var("RADIOBOX_PREFERENCES_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/preferences.json"));

        let skill_picker_enabled = std::env::var("RADIOBOX_SKILL_PICKER")
            .map(|v| {
                matches!(
                    v.trim().to_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false);
        let skill_picker_kind = match std::env::var("RADIOBOX_SKILL_PICKER_KIND")
            .unwrap_or_else(|_| "hybrid".to_string())
            .trim()
            .to_lowercase()
            .as_str()
        {
            "llm" => PickerKind::Llm,
            "classifier" => PickerKind::Classifier,
            "hybrid" => PickerKind::Hybrid,
            other => bail!(
                "RADIOBOX_SKILL_PICKER_KIND='{other}' is not recognised — expected one of \
                 `llm | classifier | hybrid`"
            ),
        };
        let skill_picker_weights_path = std::env::var("RADIOBOX_SKILL_PICKER_WEIGHTS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/picker_weights.json"));
        let skill_picker_confidence_threshold =
            std::env::var("RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(0.7);
        let no_route_wake_confidence = std::env::var("RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.80);
        let spotify_token_path = std::env::var("RADIOBOX_SPOTIFY_TOKEN_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/spotify-token.json"));
        let lights_config_path = std::env::var("RADIOBOX_LIGHTS_CONFIG_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/lights.yaml"));
        let hue_app_key_path = std::env::var("RADIOBOX_HUE_APP_KEY_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/hue-app-key.json"));
        let hue_groups_cache_path = std::env::var("RADIOBOX_HUE_GROUPS_CACHE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/hue-groups.json"));
        let shelly_credentials = shelly_credentials_from_env();
        let listen_watchdog_ms = match std::env::var("RADIOBOX_LISTEN_WATCHDOG_MS") {
            Err(_) => 20_000,
            Ok(raw) => match raw.trim().parse::<u64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_LISTEN_WATCHDOG_MS='{raw}' is not a positive integer"),
            },
        };

        // Spotify-speaker reclaim (reclaim-kitchen-spotify-speaker).
        let reclaim_enabled = std::env::var("RADIOBOX_RECLAIM_ENABLED")
            .map(|v| {
                !matches!(
                    v.trim().to_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        let reclaim_sentinel_path = std::env::var("RADIOBOX_RECLAIM_SENTINEL_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/reclaim/reclaim.request"));
        let reclaim_timeout_ms = match std::env::var("RADIOBOX_RECLAIM_TIMEOUT_MS") {
            Err(_) => 20_000,
            Ok(raw) => match raw.trim().parse::<u64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_RECLAIM_TIMEOUT_MS='{raw}' is not a positive integer"),
            },
        };
        let reclaim_poll_interval_ms = match std::env::var("RADIOBOX_RECLAIM_POLL_INTERVAL_MS") {
            Err(_) => 750,
            Ok(raw) => match raw.trim().parse::<u64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_RECLAIM_POLL_INTERVAL_MS='{raw}' is not a positive integer"),
            },
        };
        let reclaim_cooldown_ms = match std::env::var("RADIOBOX_RECLAIM_COOLDOWN_MS") {
            Err(_) => 30_000,
            Ok(raw) => match raw.trim().parse::<u64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_RECLAIM_COOLDOWN_MS='{raw}' is not a positive integer"),
            },
        };
        let autoresume_confirm_timeout_ms =
            match std::env::var("RADIOBOX_AUTORESUME_CONFIRM_TIMEOUT_MS") {
                Err(_) => 5_000,
                Ok(raw) => match raw.trim().parse::<u64>() {
                    Ok(n) if n > 0 => n,
                    _ => bail!(
                        "RADIOBOX_AUTORESUME_CONFIRM_TIMEOUT_MS='{raw}' is not a positive integer"
                    ),
                },
            };

        // Degraded force-stop fallback (stop-speaker-when-spotify-degraded).
        let forcestop_enabled = std::env::var("RADIOBOX_FORCESTOP_ENABLED")
            .map(|v| {
                !matches!(
                    v.trim().to_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            })
            .unwrap_or(true);
        let forcestop_sentinel_path = std::env::var("RADIOBOX_FORCESTOP_SENTINEL_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/radiobox/reclaim/forcestop.request"));
        let forcestop_cooldown_ms = match std::env::var("RADIOBOX_FORCESTOP_COOLDOWN_MS") {
            Err(_) => 30_000,
            Ok(raw) => match raw.trim().parse::<u64>() {
                Ok(n) if n > 0 => n,
                _ => bail!("RADIOBOX_FORCESTOP_COOLDOWN_MS='{raw}' is not a positive integer"),
            },
        };
        if skill_picker_enabled {
            tracing::info!(
                kind = skill_picker_kind.as_str(),
                threshold = skill_picker_confidence_threshold,
                "RADIOBOX_SKILL_PICKER=1 — unclaimed utterances routed via skill-picker"
            );
        }
        tracing::info!(
            threshold = no_route_wake_confidence,
            "RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE — wakeword no-route apology fires at/above this wake_confidence"
        );

        Ok(Self {
            http_listen,
            resolver_url,
            socks_proxy,
            vm_ssh,
            dry_run,
            tts_url,
            tts_enabled,
            tts_timeout_secs,
            whatsapp_bridge_url,
            shopping_list_group_jid,
            whatsapp_unpaired_sentinel,
            control_group_jid,
            whatsapp_inbound_lru_size,
            timer_state_path,
            satellite_url,
            chime_file,
            timers_enabled,
            asr_url,
            asr_timeout_ms,
            asr_fallback,
            activations_enabled,
            activations_dir,
            activations_cap,
            activations_max_wav_bytes,
            wake_phrase_strip_regex,
            preferences_path,
            skill_picker_enabled,
            skill_picker_kind,
            skill_picker_weights_path,
            skill_picker_confidence_threshold,
            no_route_wake_confidence,
            spotify_token_path,
            lights_config_path,
            hue_app_key_path,
            hue_groups_cache_path,
            shelly_credentials,
            listen_watchdog_ms,
            reclaim_enabled,
            reclaim_sentinel_path,
            reclaim_timeout_ms,
            reclaim_poll_interval_ms,
            reclaim_cooldown_ms,
            autoresume_confirm_timeout_ms,
            forcestop_enabled,
            forcestop_sentinel_path,
            forcestop_cooldown_ms,
            subsystems: SubsystemConfig::try_from_env()?,
        })
    }

    /// Build a reqwest client that routes through the SOCKS5 proxy (for Tier 2).
    pub fn proxied_client(&self) -> Result<reqwest::Client> {
        let proxy_url = self.socks_proxy.as_deref().ok_or_else(|| {
            anyhow::anyhow!(
                "SOCKS proxy not configured — is the SSH tunnel running? (ssh -D 1080 -N user@vm)"
            )
        })?;
        let proxy_url = normalize_socks_proxy_url(proxy_url);

        let proxy = reqwest::Proxy::all(proxy_url.as_ref()).map_err(|e| {
            anyhow::anyhow!("Invalid SOCKS proxy URL '{}': {}", proxy_url.as_ref(), e)
        })?;

        reqwest::Client::builder()
            .proxy(proxy)
            .user_agent("BBCSounds/2.7.0.16036 (Android 14; samsung SM-S928B)")
            .build()
            .map_err(Into::into)
    }

    /// Build a plain reqwest client (for Tier 1 RSS, no proxy needed).
    pub fn plain_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder().build().map_err(Into::into)
    }

    /// Build a client for talking to the resolver (LAN, no proxy).
    pub fn vm_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(Into::into)
    }

    pub fn listen_addr(&self) -> Result<SocketAddr> {
        validate_listen_addr(&self.http_listen)
    }
}

pub mod subsystems;
pub use subsystems::SubsystemConfig;

#[cfg(any(test, feature = "test-support"))]
mod test_default;

pub(crate) fn normalize_socks_proxy_url(proxy_url: &str) -> Cow<'_, str> {
    if let Some(rest) = proxy_url.strip_prefix("socks5://") {
        Cow::Owned(format!("socks5h://{rest}"))
    } else {
        Cow::Borrowed(proxy_url)
    }
}

fn validate_listen_addr(raw: &str) -> Result<SocketAddr> {
    raw.parse::<SocketAddr>().map_err(|e| {
        anyhow::anyhow!(
            "RADIOBOX_HTTP_LISTEN='{raw}' is not a valid listen address (expected host:port): {e}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{normalize_socks_proxy_url, Config};
    use std::sync::Mutex;

    /// Process-global guard for tests that mutate `RADIOBOX_*` env
    /// vars. `Config::from_env` reads process env directly; without
    /// serialisation, concurrent tests would race.
    pub(super) fn env_lock() -> &'static Mutex<()> {
        static LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn preferences_path_defaults_when_env_unset() {
        let _g = env_lock().lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var("RADIOBOX_PREFERENCES_PATH").ok();
        std::env::remove_var("RADIOBOX_PREFERENCES_PATH");
        std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");

        let cfg = Config::from_env().expect("config from env");
        assert_eq!(
            cfg.preferences_path.to_string_lossy(),
            "/var/lib/radiobox/preferences.json"
        );

        if let Some(v) = prev {
            std::env::set_var("RADIOBOX_PREFERENCES_PATH", v);
        }
    }

    #[test]
    fn preferences_path_reads_from_env() {
        let _g = env_lock().lock().unwrap_or_else(|p| p.into_inner());
        let prev = std::env::var("RADIOBOX_PREFERENCES_PATH").ok();
        let custom =
            std::env::temp_dir().join(format!("rb-prefs-test-{}.json", uuid::Uuid::new_v4()));
        std::env::set_var("RADIOBOX_PREFERENCES_PATH", &custom);
        std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");

        let cfg = Config::from_env().expect("config from env");
        assert_eq!(cfg.preferences_path, custom);

        if let Some(v) = prev {
            std::env::set_var("RADIOBOX_PREFERENCES_PATH", v);
        } else {
            std::env::remove_var("RADIOBOX_PREFERENCES_PATH");
        }
    }

    #[test]
    fn upgrades_socks5_to_remote_dns() {
        assert_eq!(
            normalize_socks_proxy_url("socks5://127.0.0.1:1080").as_ref(),
            "socks5h://127.0.0.1:1080"
        );
    }

    #[test]
    fn leaves_other_proxy_schemes_unchanged() {
        assert_eq!(
            normalize_socks_proxy_url("socks5h://127.0.0.1:1080").as_ref(),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            normalize_socks_proxy_url("http://127.0.0.1:3128").as_ref(),
            "http://127.0.0.1:3128"
        );
    }
}
