//! `ControlLightsSkill` — regex-claimed on/off control for configured
//! lighting zones (Shelly Gen1 relays, Hue Bridge grouped_light).
//!
//! Routing:
//! - `claims_via_regex: true` — three-condition AND (lights/lamp token +
//!   on/off token + a configured zone alias). Built dynamically from
//!   the zone set so adding a zone in YAML is enough.
//! - `picker_advertised: true` — degraded-ASR turns that drop the
//!   `lights` token still reach the skill via the picker overlay.
//! - `aggregator_order: Some(10)` — exposed as a `control_lights_zone_set`
//!   tool on the aggregator union so the LLM path can dispatch the skill
//!   when neither regex nor picker fires.
//!
//! Spoken confirmation goes through live Piper (NOT the canned-WAV
//! short-circuit) — the `{zone × state}` set will grow with future
//! zones and the bake step would scale poorly.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome,
    Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};
use tracing::{info, warn};

use super::OrchestratorContext;
use crate::config::Config;
use crate::confirmation::speak_error;

pub mod colour;
pub mod config;
pub mod hue;
pub mod shelly;
pub mod zone;

pub use config::{BackendConfig, LightsConfig, ZoneConfig};
pub use hue::{HueAppKey, HueGroupsCache, HueZone};
pub use shelly::{ShellyDevice, ShellyZone};
pub use zone::{ColorTarget, DeviceError, LightCommand, LightState, LightZone, ZoneOutcome};

/// Load YAML, build per-backend zones (Shelly inline; Hue requires
/// async bridge discovery), and return the runtime ready for skill
/// registration. Returns `Ok(None)` when no zones are configured — the
/// caller should NOT register `ControlLightsSkill` in that case.
///
/// Failure modes (each surfaces an `Err` so the orchestrator refuses
/// to start with a genuinely-malformed lights setup):
/// - lights.yaml malformed
/// - Hue zone name not present on the bridge **when the bridge is reachable**
///   (a name typo with a live bridge is operator error)
/// - Same name on both a Hue room and a Hue zone (ambiguous)
/// - Hue bridge returns 4xx during discovery (revoked/invalid app_key)
///
/// Degraded (NOT fatal — boots without the affected lighting, like the
/// Spotify token mount; see the self-healing-unattended-operation epic):
/// - Hue app_key file missing/unparseable → Hue zones are skipped, other
///   backends (Shelly) still register. The fixed unattended Pi must not
///   fail to boot the whole voice surface because one optional lighting
///   credential hasn't been paired yet.
/// - Hue app_key present but the bridge is unreachable with no groups cache
///   → Hue zones register but stay inactive, the HTTP listener still binds,
///   and a background task re-attempts discovery so the zones activate when
///   the bridge returns — no operator restart.
pub async fn init_lights_runtime(
    config: &Config,
) -> anyhow::Result<Option<Arc<LightsRuntime>>> {
    init_lights_runtime_inner(
        &config.lights_config_path,
        &config.hue_app_key_path,
        &config.hue_groups_cache_path,
    )
    .await
}

/// Path-based core of [`init_lights_runtime`], split out so the degrade
/// behaviour can be exercised with temp-file fixtures without building a
/// full [`Config`].
async fn init_lights_runtime_inner(
    lights_config_path: &Path,
    hue_app_key_path: &Path,
    hue_groups_cache_path: &Path,
) -> anyhow::Result<Option<Arc<LightsRuntime>>> {
    let cfg = LightsConfig::load_or_empty(lights_config_path)?;
    if cfg.is_empty() {
        return Ok(None);
    }

    // Shared HTTP client for Shelly LAN calls (plain HTTP, no TLS).
    let shelly_http: Arc<reqwest::Client> = Arc::new(
        reqwest::Client::builder()
            .build()
            .expect("build default reqwest client for shelly"),
    );

    // Build Hue prerequisites lazily — only when at least one Hue zone
    // is configured. A missing/unparseable app_key degrades to `None`
    // (Hue zones skipped below) rather than aborting orchestrator boot.
    let any_hue = cfg
        .zones
        .iter()
        .any(|z| matches!(&z.backend, BackendConfig::Hue { .. }));
    // `hue_state` carries the app_key, the dedicated client, and the shared
    // groups map. The map is populated when the bridge is reachable at boot
    // and stays empty (with a self-heal task running) when the bridge is
    // unreachable with no cache — Hue zones register either way and activate
    // when the map fills.
    let hue_state: Option<(HueAppKey, Arc<reqwest::Client>, hue::SharedGroups)> = if any_hue {
        match HueAppKey::load(hue_app_key_path) {
            Ok(app_key) => {
                let hue_http = hue::build_hue_client()?;
                let shared: hue::SharedGroups =
                    Arc::new(std::sync::RwLock::new(hue::HueGroupsCache::default()));
                // `?` here only propagates a FATAL discovery error (4xx auth,
                // ambiguous room/zone name, malformed response) — those abort
                // boot. A transient outage degrades instead.
                match hue::build_groups_map(
                    &hue_http,
                    app_key.bridge_ip,
                    &app_key.app_key,
                    hue_groups_cache_path,
                )
                .await?
                {
                    hue::DiscoveryOutcome::Resolved(cache) => {
                        *shared.write().expect("hue groups lock") = cache;
                    }
                    hue::DiscoveryOutcome::Degraded(reason) => {
                        warn!(
                            reason = reason.as_str(),
                            bridge = %app_key.bridge_ip,
                            "Hue bridge unreachable at boot with no cache — Hue zones registered but inactive; binding listener and scheduling periodic re-discovery (self-heal). Pair/repair with `make pair-hue` if it never recovers.",
                        );
                        hue::spawn_rediscovery(
                            hue_http.clone(),
                            app_key.bridge_ip,
                            app_key.app_key.clone(),
                            hue_groups_cache_path.to_path_buf(),
                            shared.clone(),
                        );
                    }
                }
                Some((app_key, hue_http, shared))
            }
            Err(err) => {
                warn!(
                    error = format!("{err:#}"),
                    path = %hue_app_key_path.display(),
                    "Hue app_key missing/unparseable; skipping Hue zones — lighting runs degraded (other backends unaffected). Pair with `make pair-hue` to enable Hue.",
                );
                None
            }
        }
    } else {
        None
    };

    let mut zones: Vec<(Vec<String>, Arc<dyn LightZone>)> = Vec::with_capacity(cfg.zones.len());
    for zone in &cfg.zones {
        let aliases = LightsConfig::aliases_for(zone);
        let backend: Arc<dyn LightZone> = match &zone.backend {
            BackendConfig::Shelly { devices } => {
                let devices = devices
                    .iter()
                    .map(|d| ShellyDevice {
                        ip: d.ip,
                        channel: d.channel,
                    })
                    .collect();
                Arc::new(ShellyZone::new(
                    zone.name.clone(),
                    devices,
                    shelly_http.clone(),
                ))
            }
            BackendConfig::Hue { hue_name } => {
                // Hue unavailable (app_key missing) → skip this zone so the
                // orchestrator still boots with whatever other backends work.
                let Some((app_key, hue_http, groups)) = hue_state.as_ref() else {
                    warn!(
                        zone = %zone.name,
                        "skipping Hue zone — Hue app_key unavailable",
                    );
                    continue;
                };
                // When the bridge was reachable at boot the map is populated,
                // so a configured name that isn't on the bridge is a fatal
                // misconfiguration (abort boot). When the map is empty we
                // booted degraded — DON'T validate; the zone resolves lazily
                // and self-heal will activate it.
                {
                    let guard = groups.read().expect("hue groups lock");
                    if !guard.groups.is_empty() && guard.lookup(hue_name).is_none() {
                        let actual = guard.names_in_order().join(", ");
                        anyhow::bail!(
                            "hue zone `{}` resolves to bridge name `{}` which is not present — names on the bridge: [{}]",
                            zone.name,
                            hue_name,
                            actual,
                        );
                    }
                }
                Arc::new(HueZone::new(
                    zone.name.clone(),
                    app_key.bridge_ip,
                    hue_name.clone(),
                    app_key.app_key.clone(),
                    hue_http.clone(),
                    groups.clone(),
                ))
            }
        };
        zones.push((aliases, backend));
    }

    Ok(LightsRuntime::build(zones).map(Arc::new))
}

/// The set of constructed zones the skill addresses. Built once at boot
/// from `LightsConfig` + the per-backend resolvers (Hue name discovery,
/// Shelly device list) and held on `ServerState`.
pub struct LightsRuntime {
    /// Zones in registration order. The alias regex and lookup walk this
    /// list — small N, no hashmap needed.
    pub zones: Vec<ZoneRuntime>,
    /// Compiled "lights|lamp + on|off + alias" three-condition regex. Set
    /// at construction so each claim is `is_match()` + a single split.
    pub alias_regex: Regex,
}

/// One configured zone wired to its backend implementation and its alias
/// set. Skill dispatch finds the right `LightZone` by walking these.
pub struct ZoneRuntime {
    /// All matchable aliases, lowercased and trimmed. Includes the
    /// canonical name as the first entry.
    pub aliases_lc: Vec<String>,
    pub backend: Arc<dyn LightZone>,
}

impl LightsRuntime {
    /// Find a zone by its canonical name (case-insensitive, trim). Used
    /// by the aggregator dispatch path which receives the LLM-resolved
    /// canonical name as a string. Returns `None` for unknown names so
    /// the caller can surface a clear failure rather than panicking.
    ///
    /// Matches against `backend.name()` — the single authoritative source
    /// of a zone's canonical name. (Earlier drafts compared against
    /// `aliases_lc[0]` and relied on `LightsConfig::aliases_for` putting
    /// the canonical name first; that ordering invariant is now
    /// irrelevant to lookup correctness.)
    pub fn find_by_canonical(&self, name: &str) -> Option<&ZoneRuntime> {
        let needle = name.trim().to_lowercase();
        self.zones
            .iter()
            .find(|z| z.backend.name().to_lowercase() == needle)
    }

    /// Construct from `(name, aliases, backend)` triples. Returns `None`
    /// when there are no zones so callers can avoid registering the skill.
    pub fn build(zones: Vec<(Vec<String>, Arc<dyn LightZone>)>) -> Option<Self> {
        if zones.is_empty() {
            return None;
        }
        let mut all_aliases: Vec<String> = Vec::new();
        let mut rt_zones: Vec<ZoneRuntime> = Vec::with_capacity(zones.len());
        for (aliases, backend) in zones {
            let aliases_lc: Vec<String> = aliases
                .into_iter()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            all_aliases.extend(aliases_lc.iter().cloned());
            rt_zones.push(ZoneRuntime {
                aliases_lc,
                backend,
            });
        }
        // Sort aliases longest-first so a regex alternation matches the
        // most specific alias on overlap (e.g. "outside lights" before
        // "outside"). Then escape and join.
        all_aliases.sort_by_key(|a| std::cmp::Reverse(a.len()));
        let alts = all_aliases
            .iter()
            .map(|a| regex::escape(a))
            .collect::<Vec<_>>()
            .join("|");
        let pattern = format!(r"(?i)\b(lights?|lamp)\b.*\b(on|off)\b|\b(on|off)\b.*\b(lights?|lamp)\b|\b({alts})\b");
        // We don't actually use this single big regex for dispatch (we
        // re-check each condition independently); the existence of the
        // compiled alternation is what's useful for early-exit shape.
        let alias_regex = Regex::new(&pattern).expect("compile lights alias regex");
        Some(Self {
            zones: rt_zones,
            alias_regex,
        })
    }
}

/// A matched lights intent — either a binary on/off command or a resolved
/// colour/white/scene command.
pub enum MatchedIntent<'a> {
    OnOff {
        zone: &'a ZoneRuntime,
        on: bool,
    },
    Colour {
        zone: &'a ZoneRuntime,
        resolved: colour::ResolvedLight,
    },
}

impl<'a> MatchedIntent<'a> {
    fn zone(&self) -> &'a ZoneRuntime {
        match self {
            MatchedIntent::OnOff { zone, .. } | MatchedIntent::Colour { zone, .. } => zone,
        }
    }
}

/// Three-condition AND match. Returns the matched zone and the requested
/// command.
///
/// Conditions, all required:
/// 1. `\b(lights?|lamp)\b`
/// 2. Either `\b(on|off)\b` (binary) OR a `<description>` that resolves to a
///    named colour / white tone / scene (see [`colour::resolve`]). A
///    description that resolves to none of those does NOT claim.
/// 3. Any configured alias (case-insensitive, word-bounded).
///
/// Articles ("the kitchen") are tolerated implicitly by word boundaries.
pub fn match_intent<'a>(runtime: &'a LightsRuntime, text: &str) -> Option<MatchedIntent<'a>> {
    static LIGHTS_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(lights?|lamp)\b").unwrap());
    static STATE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(on|off)\b").unwrap());

    if !LIGHTS_RE.is_match(text) {
        return None;
    }

    // Resolve the zone first (condition 3) — required for both command
    // shapes. Longest alias wins ("outside lights" beats "outside").
    let lc = text.to_lowercase();
    let mut candidate: Option<(&ZoneRuntime, usize)> = None;
    for zone in &runtime.zones {
        for alias in &zone.aliases_lc {
            if find_word_bounded(&lc, alias).is_some() {
                let len = alias.len();
                if candidate.map(|(_, l)| len > l).unwrap_or(true) {
                    candidate = Some((zone, len));
                }
            }
        }
    }
    let (zone, _) = candidate?;

    // Binary on/off takes precedence when present and unambiguous; a colour
    // description never overrides an explicit on/off verb. Otherwise try to
    // resolve a colour/white/scene description.
    if let Some(state_match) = STATE_RE.captures(text) {
        let on = match state_match.get(0)?.as_str().to_lowercase().as_str() {
            "on" => true,
            "off" => false,
            _ => return None,
        };
        return Some(MatchedIntent::OnOff { zone, on });
    }
    let resolved = colour::resolve(text)?;
    Some(MatchedIntent::Colour { zone, resolved })
}

/// Substring search with word boundaries — equivalent to `\bALIAS\b` but
/// cheaper for many short fixed strings than building one big alternation.
fn find_word_bounded(haystack: &str, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    let mut start = 0usize;
    while start + nlen <= bytes.len() {
        match haystack[start..].find(needle) {
            Some(rel) => {
                let pos = start + rel;
                let before_ok = pos == 0
                    || !bytes[pos - 1].is_ascii_alphanumeric() && bytes[pos - 1] != b'_';
                let after = pos + nlen;
                let after_ok = after == bytes.len()
                    || !bytes[after].is_ascii_alphanumeric() && bytes[after] != b'_';
                if before_ok && after_ok {
                    return Some(pos);
                }
                start = pos + 1;
            }
            None => return None,
        }
    }
    None
}

pub struct ControlLightsSkill {
    runtime: Arc<LightsRuntime>,
}

impl ControlLightsSkill {
    pub fn new(runtime: Arc<LightsRuntime>) -> Self {
        Self { runtime }
    }
}

static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(10),
    // Lights must claim before BBC and Spotify so a hypothetical
    // collision (e.g. "play the kitchen lights playlist") doesn't get
    // stolen by a music-keyword regex. NowPlaying, PlaybackControl,
    // StopEverything stay first because they operate on the active
    // playback session, not a lighting zone.
    //
    // **Hard dependency**: if either `bbc` or `spotify` is ever removed
    // from the production registry while this skill is still
    // registered, `SkillRegistry::build` will panic at boot
    // ("no skill with that id is registered" — see
    // `registry.rs:unknown_before_reference_panics` test). Update this
    // `before:` list in the same change that drops the referent skill.
    before: &["bbc", "spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for ControlLightsSkill {
    fn id(&self) -> &'static str {
        "control_lights"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "control configured lighting zones (kitchen, balcony): on/off, plus colour / white tone / scene on colour-capable (Hue) zones"
    }

    /// Claim-only skill: `try_dispatch` returns `None` so the registry's
    /// claim phase is the sole entry point. The default `dispatch` impl
    /// will never run because `claim` returns `Some` with a stashed state.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let _matched = match_intent(&self.runtime, &utt.text)?;
        Some(Claim::empty().with_diagnostic("lights-regex"))
    }

    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        let Some(matched) = match_intent(&self.runtime, &utt.text) else {
            // Shouldn't happen — claim ran first. Defensive guard.
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                "control_lights dispatch invoked but utterance no longer matches",
            )
            .with_tool("control_lights_zone_set"));
        };
        let zone = matched.zone();
        match matched {
            MatchedIntent::OnOff { on, .. } => {
                let cmd = if on { LightCommand::On } else { LightCommand::Off };
                Ok(dispatch_zone(ctx, &zone.backend, cmd, None, IntentVia::Regex).await)
            }
            MatchedIntent::Colour { resolved, .. } => Ok(dispatch_zone(
                ctx,
                &zone.backend,
                resolved.command,
                Some(&resolved.canonical),
                IntentVia::Regex,
            )
            .await),
        }
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(radiobox_common::skill_prompts::CONTROL_LIGHTS_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        radiobox_common::skill_prompts::control_lights_tools()
    }
}

/// Aggregator-path dispatch. Used by `LlmFallthroughSkill::dispatch_resolved`
/// when the LLM picked `control_lights_zone_set` from the union (the
/// ASR-degraded safety net path). The canonical zone name comes from the
/// resolved command; we look it up against the runtime stashed on
/// `ServerState`. When `ServerState.lights_runtime` is `None` (no zones
/// configured on this host), we surface a spoken validation error rather
/// than silently dropping the command.
pub(crate) async fn dispatch_lights_resolved(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let (zone_name, on, description) = match &resolved.playable {
        ResolvedPlayable::ControlLightsZoneSet {
            zone,
            on,
            description,
        } => (zone, *on, description.as_deref()),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_lights_resolved called with non-lights playable: {other:?}"),
            )
            .with_tool("control_lights_zone_set"));
        }
    };
    let Some(runtime) = ctx.state.lights_runtime.as_ref() else {
        warn!(
            zone = zone_name.as_str(),
            "control_lights_zone_set dispatched on a host with no lights runtime — \
             check that lights.yaml has zones and that the orchestrator restarted"
        );
        return Err(SkillFailure::new(
            SkillFailureKind::Validation,
            "no lighting zones configured on this host",
        )
        .with_tool("control_lights_zone_set"));
    };
    let Some(zone) = runtime.find_by_canonical(zone_name) else {
        let available: Vec<&str> = runtime
            .zones
            .iter()
            .filter_map(|z| z.aliases_lc.first().map(String::as_str))
            .collect();
        warn!(
            zone = zone_name.as_str(),
            available = ?available,
            "control_lights_zone_set named a zone that is not configured"
        );
        return Err(SkillFailure::new(
            SkillFailureKind::UnknownEntity,
            format!(
                "lighting zone `{}` is not configured (configured: {:?})",
                zone_name, available
            ),
        )
        .with_tool("control_lights_zone_set"));
    };
    // A colour/white/scene description resolves deterministically here —
    // the LLM only extracted the slot. An unresolvable description on the
    // aggregator path is a validation error (we already committed to the
    // lights tool), surfaced as a spoken failure upstream.
    if let Some(desc) = description {
        let Some(resolved_light) = colour::resolve(desc) else {
            warn!(
                zone = zone_name.as_str(),
                description = desc,
                "control_lights_zone_set description did not resolve to a colour/white/scene"
            );
            return Err(SkillFailure::new(
                SkillFailureKind::UnknownEntity,
                format!("don't know the colour/scene `{desc}`"),
            )
            .with_tool("control_lights_zone_set"));
        };
        info!(
            zone = zone_name.as_str(),
            description = resolved_light.canonical.as_str(),
            "dispatching lights colour via aggregator path"
        );
        return Ok(dispatch_zone(
            ctx,
            &zone.backend,
            resolved_light.command,
            Some(&resolved_light.canonical),
            via,
        )
        .await);
    }
    info!(
        zone = zone_name.as_str(),
        state = if on { "on" } else { "off" },
        "dispatching lights via aggregator path"
    );
    let cmd = if on { LightCommand::On } else { LightCommand::Off };
    Ok(dispatch_zone(ctx, &zone.backend, cmd, None, via).await)
}

/// Issue the zone command and the spoken confirmation concurrently. The
/// device call is NOT gated on Piper readiness — per the spec, the bulb
/// must flip on the zone's latency budget regardless of TTS cold-start
/// jitter.
///
/// `canonical` is the resolved colour/white/scene description for a `Set`
/// command (e.g. `"sea green"`, `"bright warm white"`). It drives the
/// `"Setting the {zone} lights to {description}."` confirmation and the
/// `state` reported in the result. For on/off it is `None`.
pub async fn dispatch_zone(
    ctx: &OrchestratorContext,
    zone: &Arc<dyn LightZone>,
    cmd: LightCommand,
    canonical: Option<&str>,
    via: IntentVia,
) -> SkillOutcome {
    let zone_name = zone.name().to_string();
    // The `state` string reported in the JSON result and the activation
    // args. On/off speak the literal verb; a colour command reports its
    // canonical description.
    let state_word: String = match (&cmd, canonical) {
        (LightCommand::On, _) => "on".to_string(),
        (LightCommand::Off, _) => "off".to_string(),
        (LightCommand::Set(_), Some(desc)) => desc.to_string(),
        (LightCommand::Set(_), None) => "set".to_string(),
    };
    let is_colour = matches!(cmd, LightCommand::Set(_));
    let outcome = zone.set(cmd).await;
    let (success, spoken, partial_count) = match &outcome {
        ZoneOutcome::Ok { partial_failures } => {
            let spoken = if is_colour {
                // Fixed colour-confirmation syntax (spec): canonical zone
                // name + canonical resolved description.
                format!(
                    "Setting the {} lights to {}.",
                    zone_name,
                    canonical.unwrap_or("that")
                )
            } else {
                format!("{} lights {}", zone_name, state_word)
            };
            (true, spoken, partial_failures.len())
        }
        ZoneOutcome::AllFailed { errors } => {
            for e in errors {
                warn!(
                    zone = zone_name.as_str(),
                    device = e.device.as_str(),
                    reason = e.reason.as_str(),
                    "zone command failed for device",
                );
            }
            (
                false,
                format!("{} lights aren't responding", zone_name),
                0,
            )
        }
        ZoneOutcome::Unsupported => {
            // Colour/scene command on a backend that can't change colour
            // (e.g. a Shelly relay). NO state change happened; speak a
            // polite refusal.
            (
                false,
                format!("the {} lights can't change colour", zone_name),
                0,
            )
        }
    };
    // Both `tokio::spawn` calls below are detached: a panic inside the
    // closure body would NOT surface as an orchestrator error because
    // the `JoinHandle` is dropped. This is acceptable for the lights
    // path because both bodies are simple I/O wrappers (`cancel_ack` →
    // POST to loopback; `speak_error` → POST to Piper) and a panic
    // there would represent a bug in the satellite/Piper clients
    // themselves, which would already be logged at their own seams.
    // Cancel the satellite's deferred speech-ack synchronously BEFORE
    // spawning the Piper call. The device command has already returned;
    // the satellite would otherwise play its short "done" tick at
    // `T_end + RADIOBOX_ACK_GRACE_MS`, then our TTS phrase would land on
    // top. Fire-and-forget (the cancel is a hint, not load-bearing —
    // worst case the two audio clips overlap briefly).
    let cancel_satellite = ctx.state.satellite_client.clone();
    tokio::spawn(async move {
        if let Err(err) = cancel_satellite.cancel_ack().await {
            warn!(
                event = "ack.cancel_failed",
                error = %err,
                "satellite /cancel-ack failed before lights TTS; deferred ack may collide"
            );
        }
    });
    // Fire the Piper call but do NOT await it — the orchestrator's reply
    // returns immediately and the WAV arrives when synthesis completes.
    // Cloning state is cheap (Arc) and avoids holding the dispatch
    // future open on cold-start jitter.
    let state = ctx.state.clone();
    let spoken_for_tts = spoken.clone();
    let zone_for_log = zone_name.clone();
    tokio::spawn(async move {
        // `speak_error` is the public Piper entry point that skips the
        // canned-WAV short-circuit; we use it for both success and
        // failure to honour the spec ("SHALL NOT be served from the
        // canned-WAV short-circuit pool"). It returns `Option<TtsDiagnostic>`
        // — `None` means TTS is disabled or the synth failed. We log
        // both cases so a silent failure is visible in the journal.
        match speak_error(&state, &spoken_for_tts).await {
            Some(diag) if diag.success => {
                info!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    "lights tts spoken"
                );
            }
            Some(diag) => {
                warn!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    error = ?diag.error,
                    "lights tts synth failed"
                );
            }
            None => {
                warn!(
                    zone = zone_for_log.as_str(),
                    text = spoken_for_tts.as_str(),
                    "lights tts disabled or unreachable — no spoken confirmation"
                );
            }
        }
    });

    SkillOutcome {
        via,
        tool: Some("control_lights_zone_set".to_string()),
        result: json!({
            "zone": zone_name,
            "state": state_word,
            "success": success,
            "partial_failures": partial_count,
        }),
        confirmation: None, // spoken above; do not double-speak
        activation_args: json!({
            "zone": zone_name,
            "state": state_word,
        }),
        attributed_skill: Some("control_lights"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Fixture backend that records each `set` call. Lets unit tests
    /// inspect the dispatched command without spinning up real HTTP.
    struct RecordingZone {
        name: String,
        log: Arc<Mutex<Vec<LightCommand>>>,
        outcome: ZoneOutcome,
    }

    #[async_trait]
    impl LightZone for RecordingZone {
        fn name(&self) -> &str {
            &self.name
        }
        async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
            self.log.lock().unwrap().push(cmd);
            self.outcome.clone()
        }
    }

    fn runtime_with(zones: Vec<(Vec<&str>, Arc<dyn LightZone>)>) -> LightsRuntime {
        LightsRuntime::build(
            zones
                .into_iter()
                .map(|(aliases, b)| (aliases.iter().map(|s| s.to_string()).collect(), b))
                .collect(),
        )
        .unwrap()
    }

    fn fixture_zone(name: &str) -> (Arc<dyn LightZone>, Arc<Mutex<Vec<LightCommand>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let backend = RecordingZone {
            name: name.into(),
            log: log.clone(),
            outcome: ZoneOutcome::Ok {
                partial_failures: vec![],
            },
        };
        (Arc::new(backend) as Arc<dyn LightZone>, log)
    }

    /// Assert a match is an on/off command for `zone` with state `on`.
    fn assert_onoff(m: Option<MatchedIntent<'_>>, zone: &str, on: bool) {
        match m {
            Some(MatchedIntent::OnOff { zone: z, on: o }) => {
                assert_eq!(z.backend.name(), zone);
                assert_eq!(o, on);
            }
            other => panic!("expected OnOff({zone}, {on}), got {:?}", other.is_some()),
        }
    }

    #[test]
    fn match_on_with_canonical_zone() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen", "the kitchen"], kitchen)]);
        assert_onoff(
            match_intent(&runtime, "turn the kitchen lights on"),
            "kitchen",
            true,
        );
    }

    #[test]
    fn match_off_with_alias() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        assert_onoff(match_intent(&runtime, "outside lights off"), "balcony", false);
    }

    #[test]
    fn colour_phrasing_without_on_off_claims_as_colour() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        match match_intent(&runtime, "balcony lights purple") {
            Some(MatchedIntent::Colour { zone, resolved }) => {
                assert_eq!(zone.backend.name(), "balcony");
                assert_eq!(resolved.canonical, "purple");
            }
            _ => panic!("expected a colour match"),
        }
    }

    #[test]
    fn set_to_colour_phrasing_claims_as_colour() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        match match_intent(&runtime, "set the balcony lights to sea green") {
            Some(MatchedIntent::Colour { resolved, .. }) => {
                assert_eq!(resolved.canonical, "sea green");
            }
            _ => panic!("expected a colour match"),
        }
    }

    #[test]
    fn unresolvable_colour_does_not_claim() {
        let (balcony, _) = fixture_zone("balcony");
        let runtime = runtime_with(vec![(vec!["balcony", "outside"], balcony)]);
        assert!(match_intent(&runtime, "set the balcony lights to banana milkshake").is_none());
    }

    #[test]
    fn no_state_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen lights").is_none());
    }

    #[test]
    fn no_zone_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "turn off the lights").is_none());
    }

    #[test]
    fn no_lights_token_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen on").is_none());
    }

    #[test]
    fn brightness_phrasing_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        // No "on" or "off" — "to fifty percent" is not a binary state.
        assert!(match_intent(&runtime, "kitchen lights to fifty percent").is_none());
    }

    #[test]
    fn longer_alias_wins_overlap() {
        let (balcony, _) = fixture_zone("balcony");
        let (outside, _) = fixture_zone("outside-detached");
        let runtime = runtime_with(vec![
            (vec!["balcony", "outside lights"], balcony),
            (vec!["outside"], outside),
        ]);
        let matched = match_intent(&runtime, "outside lights off").expect("should claim");
        assert_eq!(matched.zone().backend.name(), "balcony");
    }

    #[test]
    fn case_insensitive_and_article_tolerant() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen", "the kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "TURN THE KITCHEN LIGHTS ON").is_some());
        assert!(match_intent(&runtime, "Hey jarvis, the kitchen lights off").is_some());
    }

    #[test]
    fn lamp_synonym_claims() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "kitchen lamp on").is_some());
    }

    #[test]
    fn newly_configured_room_is_addressable() {
        // N-zone support: a third zone added to the runtime (e.g. `study`)
        // is voice-addressable and resolves to its canonical name.
        let (kitchen, _) = fixture_zone("kitchen");
        let (balcony, _) = fixture_zone("balcony");
        let (study, _) = fixture_zone("study");
        let runtime = runtime_with(vec![
            (vec!["kitchen"], kitchen),
            (vec!["balcony", "outside"], balcony),
            (vec!["study", "the study"], study),
        ]);
        assert_onoff(match_intent(&runtime, "study lights off"), "study", false);
        assert_onoff(
            match_intent(&runtime, "turn the study lights on"),
            "study",
            true,
        );
    }

    #[test]
    fn unknown_zone_does_not_claim() {
        let (kitchen, _) = fixture_zone("kitchen");
        let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
        assert!(match_intent(&runtime, "turn the garage lights on").is_none());
    }

    #[tokio::test]
    async fn build_runtime_returns_none_when_no_zones() {
        let rt = LightsRuntime::build(vec![]);
        assert!(rt.is_none());
    }

    /// Regression for the from-scratch boot crash: a Hue zone is configured
    /// but the app_key file is absent (paired out-of-band via `make pair-hue`,
    /// not part of bootstrap). The orchestrator must DEGRADE — skip the Hue
    /// zone, keep other backends, and boot — not refuse to start.
    #[tokio::test]
    async fn missing_hue_app_key_degrades_skipping_hue_keeping_shelly() {
        let dir = tempfile::tempdir().unwrap();
        let lights = dir.path().join("lights.yaml");
        std::fs::write(
            &lights,
            r#"zones:
- name: kitchen
  aliases: [the kitchen]
  backend: shelly
  devices:
  - ip: 192.168.2.197
    channel: 0
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
        )
        .unwrap();
        // app_key file deliberately does NOT exist.
        let missing_app_key = dir.path().join("hue-app-key.json");
        let cache = dir.path().join("hue-groups.json");

        let rt = init_lights_runtime_inner(&lights, &missing_app_key, &cache)
            .await
            .expect("missing Hue app_key must degrade, not error")
            .expect("the Shelly zone keeps lighting registered");

        assert!(
            rt.find_by_canonical("kitchen").is_some(),
            "Shelly zone retained when Hue is unavailable"
        );
        assert!(
            rt.find_by_canonical("balcony").is_none(),
            "Hue zone skipped when the app_key is missing"
        );
    }

    /// Regression for the boot crash (BREAKING spec change): a Hue zone is
    /// configured, the app_key IS present, but the bridge is unreachable and
    /// there is no groups cache. The orchestrator must DEGRADE — register
    /// the Hue zone (inactive) plus any other backends and boot — not abort.
    /// A later discovery (self-heal) activates the zone without a restart.
    #[tokio::test]
    async fn unreachable_bridge_no_cache_degrades_and_registers_zone() {
        let dir = tempfile::tempdir().unwrap();
        let lights = dir.path().join("lights.yaml");
        std::fs::write(
            &lights,
            r#"zones:
- name: kitchen
  aliases: [the kitchen]
  backend: shelly
  devices:
  - ip: 192.168.2.197
    channel: 0
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
        )
        .unwrap();
        // app_key present and valid, pointing at an unreachable bridge
        // (127.0.0.1:1 → connection refused, fast). No cache file.
        let app_key = dir.path().join("hue-app-key.json");
        std::fs::write(
            &app_key,
            r#"{"app_key":"valid-key","bridge_ip":"127.0.0.1"}"#,
        )
        .unwrap();
        let cache = dir.path().join("hue-groups.json");

        let rt = init_lights_runtime_inner(&lights, &app_key, &cache)
            .await
            .expect("unreachable bridge with no cache must degrade, not abort")
            .expect("zones are registered");

        // BOTH zones registered — the Hue zone is present (inactive) so it
        // self-heals; the Shelly zone works immediately.
        assert!(rt.find_by_canonical("kitchen").is_some());
        assert!(
            rt.find_by_canonical("balcony").is_some(),
            "degraded Hue zone is still registered (activates on self-heal)"
        );
    }

    /// All-Hue config with no app_key → every zone is skipped → no zones →
    /// `Ok(None)` (skill not registered) and the orchestrator still boots.
    #[tokio::test]
    async fn hue_only_config_with_missing_app_key_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let lights = dir.path().join("lights.yaml");
        std::fs::write(
            &lights,
            r#"zones:
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
        )
        .unwrap();

        let rt = init_lights_runtime_inner(
            &lights,
            &dir.path().join("absent.json"),
            &dir.path().join("cache.json"),
        )
        .await
        .expect("missing Hue app_key must degrade, not error");

        assert!(
            rt.is_none(),
            "all-Hue config with no app_key resolves to zero zones"
        );
    }

    #[test]
    fn find_by_canonical_resolves_against_backend_name_not_alias_order() {
        // Pin the contract: lookup is by `backend.name()`, NOT by the
        // first element of the aliases list. This protects against a
        // YAML edit that lists aliases before the canonical name.
        let (kitchen_backend, _) = fixture_zone("kitchen");
        // Aliases list intentionally puts a non-canonical name first.
        let runtime = LightsRuntime::build(vec![(
            vec!["the kitchen".to_string(), "kitchen".to_string()],
            kitchen_backend,
        )])
        .expect("runtime");
        let found = runtime.find_by_canonical("kitchen").expect("kitchen");
        assert_eq!(found.backend.name(), "kitchen");
        assert!(runtime.find_by_canonical("the kitchen").is_none());
    }

    #[test]
    fn find_by_canonical_is_case_insensitive_and_trims() {
        let (balcony_backend, _) = fixture_zone("balcony");
        let runtime = LightsRuntime::build(vec![(
            vec!["balcony".to_string()],
            balcony_backend,
        )])
        .expect("runtime");
        assert!(runtime.find_by_canonical("BALCONY").is_some());
        assert!(runtime.find_by_canonical("  balcony  ").is_some());
        assert!(runtime.find_by_canonical("garage").is_none());
    }
}
