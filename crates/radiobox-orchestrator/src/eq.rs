//! Content-aware speaker EQ for the AudioPro A10 MkII.
//!
//! The A10 plays our audio over the 3.5mm analog line-in (the `direct-48k`
//! XVF DAC feed), but its EQ is controlled out-of-band over the LinkPlay
//! HTTP API (`http://<host>/httpapi.asp?command=...`). Verified that
//! `EQLoad:<preset>` reports `source_name:auxIn` — i.e. the preset shapes the
//! line-in we feed it, which is what makes this worth doing.
//!
//! On every successful play the orchestrator classifies the content as
//! [`EqProfile::Music`] or [`EqProfile::Voice`] and unconditionally switches
//! the A10 to the matching preset (default `Dance` / `Spoken Word`) — no
//! dedupe against the previous classification, so the EQ re-arms after an
//! A10 power-cycle (it ships EQ globally OFF) and spoken stations like
//! Radio 4 stop sounding muffled under a music curve.
//!
//! This is a best-effort cosmetic side effect: an unreachable or slow A10
//! must never block or fail playback. See [[reference_a10_audiopro_linkplay]].

use std::time::Duration;

use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};

use crate::server::BbcContentKind;
use crate::spotify::ContextKind;

/// Which tonal curve suits the current content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqProfile {
    /// Music stations / tracks — bass+treble forward (e.g. "Dance").
    Music,
    /// Speech: talk stations, podcasts, on-demand programmes — mid-forward
    /// clarity (e.g. "Spoken Word").
    Voice,
}

/// Deployment config for the A10 EQ side effect. Parsed by
/// [`EqConfig::from_lookup`] into `Config.subsystems.eq`. Disabled by
/// default — only the Pi host turns it on.
#[derive(Debug, Clone)]
pub struct EqConfig {
    pub enabled: bool,
    /// Bare host (or host:port) of the A10, e.g. `audio-pro.aduki.co.uk`.
    pub host: String,
    pub music_preset: String,
    pub voice_preset: String,
    pub timeout: Duration,
    /// How many *consecutive* failed EQ applies count as "the A10 is gone".
    /// At this count the orchestrator emits ONE throttled WARN and flips
    /// `/health`'s `a10.reachable` to false; see [`A10State`].
    pub unreachable_plays: u32,
    /// Nudge the A10's line-in gate before unprompted speech
    /// ([`crate::a10_gate`]). Its own switch, rendered from the same
    /// `a10_gate_nudge_enabled` inventory var as the satellite's wake-path
    /// nudge, so one rollback flag covers both. Shares `host` with the EQ.
    pub gate_nudge_enabled: bool,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            music_preset: "Dance".to_string(),
            voice_preset: "Spoken Word".to_string(),
            timeout: Duration::from_millis(2000),
            unreachable_plays: 3,
            gate_nudge_enabled: false,
        }
    }
}

impl EqConfig {
    /// Parse from an env lookup; read once at startup by
    /// [`crate::config::SubsystemConfig`].
    pub fn from_lookup(get: crate::config::subsystems::EnvLookup<'_>) -> Self {
        let d = Self::default();
        let flag = |name: &str, default: bool| {
            get(name)
                .map(|v| {
                    matches!(
                        v.trim().to_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                })
                .unwrap_or(default)
        };
        let enabled = flag("RADIOBOX_A10_EQ_ENABLED", d.enabled);
        let gate_nudge_enabled = flag("RADIOBOX_A10_GATE_NUDGE_ENABLED", d.gate_nudge_enabled);
        let host = get("RADIOBOX_A10_EQ_HOST").unwrap_or(d.host);
        let music_preset = get("RADIOBOX_A10_EQ_MUSIC_PRESET")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(d.music_preset);
        let voice_preset = get("RADIOBOX_A10_EQ_VOICE_PRESET")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(d.voice_preset);
        let timeout = get("RADIOBOX_A10_EQ_TIMEOUT_MS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n > 0)
            .map(Duration::from_millis)
            .unwrap_or(d.timeout);
        let unreachable_plays = get("RADIOBOX_A10_UNREACHABLE_PLAYS")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(d.unreachable_plays);
        Self {
            enabled,
            host,
            music_preset,
            voice_preset,
            timeout,
            unreachable_plays,
            gate_nudge_enabled,
        }
    }

    /// True when the feature is on AND a host is configured. A no-host
    /// "enabled" config is treated as off so callers can skip the spawn.
    pub fn active(&self) -> bool {
        self.enabled && !self.host.trim().is_empty()
    }

    /// True when the gate nudge is on AND a host is configured —
    /// independent of the EQ switch ([`Self::active`]).
    pub fn gate_nudge_active(&self) -> bool {
        self.gate_nudge_enabled && !self.host.trim().is_empty()
    }

    pub fn preset_for(&self, profile: EqProfile) -> &str {
        match profile {
            EqProfile::Music => &self.music_preset,
            EqProfile::Voice => &self.voice_preset,
        }
    }
}

/// Classify a BBC play. On-demand programmes default to [`EqProfile::Voice`]
/// (the overwhelming majority are speech — podcasts, drama, documentaries);
/// live is keyed off the station. `station_id` should be the canonical id
/// (resolve aliases via [`radiobox_common::stations::resolve_station`] first);
/// unknown live stations fall through to Voice as the safe default.
pub fn classify_bbc(station_id: &str, kind: BbcContentKind) -> EqProfile {
    if matches!(kind, BbcContentKind::OnDemand) {
        return EqProfile::Voice;
    }
    match station_id {
        "bbc_radio_one" | "bbc_radio_two" | "bbc_radio_three" | "bbc_6music" | "bbc_1xtra"
        | "bbc_asian_network" => EqProfile::Music,
        // radio4 / 4extra / 5live / world_service / unknown → speech.
        _ => EqProfile::Voice,
    }
}

/// Classify a Spotify play: podcasts (shows/episodes) are speech; tracks,
/// albums, playlists and artists are music.
pub fn classify_spotify(kind: &ContextKind) -> EqProfile {
    match kind {
        ContextKind::Show | ContextKind::Episode => EqProfile::Voice,
        _ => EqProfile::Music,
    }
}

/// Schemes tried in order. The A10 runs `securemode=1` (`security: https/2.0`)
/// and consistently serves the API on HTTPS :443 with a self-signed cert; its
/// plain HTTP :80 is only intermittently up. We try HTTPS first and fall back
/// to HTTP so either firmware/state works. The first scheme whose `EQOn` lands
/// is reused for the `EQLoad`.
pub(crate) const EQ_SCHEMES: [&str; 2] = ["https", "http"];

/// Send `EQOn` then `EQLoad:<preset>` to the A10. Best-effort: returns `true`
/// only when both succeed, `false` on any failure (logged, never propagated).
/// `EQOn` is sent on every play so the EQ re-arms after an A10 power-cycle
/// (it ships globally OFF, in which case a loaded preset does nothing).
///
/// Builds its own client (the A10's cert is self-signed, so cert verification
/// is disabled for this host only — never the shared orchestrator client).
pub async fn apply_eq(cfg: &EqConfig, profile: EqProfile) -> bool {
    apply_eq_result(cfg, profile).await.is_ok()
}

/// As [`apply_eq`], but reporting *why* the attempt failed so the
/// reachability counter ([`A10State`]) can surface it on `/health`.
/// `Err` on an inactive config too — callers that record into the state
/// must check [`EqConfig::active`] themselves first, because a skipped
/// play is not evidence of an unreachable speaker.
pub async fn apply_eq_result(cfg: &EqConfig, profile: EqProfile) -> Result<(), String> {
    if !cfg.active() {
        return Err("A10 EQ is not configured".to_string());
    }
    let client = match reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(cfg.timeout)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(target: "eq", error = %e, "A10 EQ client build failed");
            return Err(format!("EQ client build failed: {e}"));
        }
    };
    let preset = cfg.preset_for(profile);
    let encoded = utf8_percent_encode(preset, NON_ALPHANUMERIC).to_string();
    let eqload = format!("EQLoad:{encoded}");

    for scheme in EQ_SCHEMES {
        match send_command(&client, scheme, &cfg.host, "EQOn").await {
            Ok(()) => {
                // Reuse the scheme that just worked for the preset load.
                if let Err(e) = send_command(&client, scheme, &cfg.host, &eqload).await {
                    tracing::warn!(target: "eq", scheme, preset, error = %e, "A10 EQLoad failed");
                    return Err(format!("EQLoad failed over {scheme}: {e}"));
                }
                tracing::info!(target: "eq", scheme, ?profile, preset, "A10 EQ applied");
                return Ok(());
            }
            Err(e) => {
                tracing::debug!(target: "eq", scheme, error = %e, "A10 EQOn attempt failed");
            }
        }
    }
    tracing::warn!(target: "eq", host = %cfg.host, "A10 unreachable on https and http");
    Err(format!("{} unreachable on https and http", cfg.host))
}

/// Rolling reachability of the A10, driven by the EQ applies themselves —
/// there is no separate probe, because an EQ apply IS the probe (one runs on
/// every play). Surfaced as `/health`'s `a10` block and as ONE throttled WARN.
///
/// Only *real attempts* are recorded: an inactive config or a living-room zone
/// skip never touches the counter, because a play we deliberately skipped says
/// nothing about whether the speaker is on the network.
///
/// Before any attempt since boot the state reads `reachable: true,
/// consecutive_failures: 0` — unknown is deliberately NOT unreachable here
/// (unlike the ranker probe's tri-state `"unknown"`): the A10 is a best-effort
/// cosmetic device and a box that simply hasn't played anything yet must not
/// report a broken speaker.
#[derive(Debug)]
pub struct A10State {
    threshold: u32,
    inner: tokio::sync::RwLock<A10Inner>,
}

#[derive(Debug, Default, Clone)]
struct A10Inner {
    consecutive_failures: u32,
    last_ok_at: Option<String>,
    last_error: Option<String>,
    /// True once the threshold WARN has been emitted — the throttle. Cleared
    /// by the next success, so a later outage warns again.
    warned: bool,
}

/// Point-in-time copy of [`A10State`] — and `/health`'s `a10` block (no lock
/// held by the caller, no network I/O, so it stays inside the
/// liveness-critical `/health` latency budget).
///
/// Informational ONLY, for the same reason `RankerHealth` and `SpotifyHealth`
/// are: `/health` drives Quadlet `HealthOnFailure=kill`, and the A10 is a
/// best-effort *cosmetic* device — a speaker off the network is not an
/// orchestrator liveness failure, and letting it flip the response would turn
/// an unplugged speaker into a restart storm.
#[derive(Debug, Clone, serde::Serialize)]
pub struct A10Health {
    /// False only once `consecutive_failures` reaches the configured
    /// threshold (`RADIOBOX_A10_UNREACHABLE_PLAYS`, default 3). Before any
    /// attempt since boot this is `true`: unknown is NOT unreachable.
    pub reachable: bool,
    pub consecutive_failures: u32,
    /// RFC3339 of the last successful EQ apply; JSON `null` if none since
    /// boot (serialised as null, not omitted — "reachable" is thin without
    /// "when did it last answer?").
    pub last_ok_at: Option<String>,
    /// Why the most recent apply failed; `null` after a success.
    pub last_error: Option<String>,
}

impl Default for A10State {
    fn default() -> Self {
        Self::new(EqConfig::default().unreachable_plays)
    }
}

impl A10State {
    pub fn new(threshold: u32) -> Self {
        Self {
            threshold: threshold.max(1),
            inner: tokio::sync::RwLock::new(A10Inner::default()),
        }
    }

    pub async fn snapshot(&self) -> A10Health {
        let inner = self.inner.read().await;
        A10Health {
            reachable: inner.consecutive_failures < self.threshold,
            consecutive_failures: inner.consecutive_failures,
            last_ok_at: inner.last_ok_at.clone(),
            last_error: inner.last_error.clone(),
        }
    }

    async fn record_success(&self) {
        let mut inner = self.inner.write().await;
        let was_unreachable = inner.warned;
        inner.consecutive_failures = 0;
        inner.last_ok_at = Some(crate::server::now_rfc3339());
        inner.last_error = None;
        inner.warned = false;
        drop(inner);
        if was_unreachable {
            tracing::info!(target: "eq", "A10 reachable again");
        }
    }

    async fn record_failure(&self, host: &str, error: String) {
        let mut inner = self.inner.write().await;
        inner.consecutive_failures = inner.consecutive_failures.saturating_add(1);
        inner.last_error = Some(error);
        let consecutive = inner.consecutive_failures;
        let first_time_over = consecutive >= self.threshold && !inner.warned;
        if first_time_over {
            inner.warned = true;
        }
        drop(inner);
        if first_time_over {
            // Exactly one WARN per outage. The per-call warnings inside
            // `apply_eq_result` stay (the spec requires a warning per failed
            // apply); this one is the throttled, alertable summary.
            tracing::warn!(
                target: "eq",
                host = %host,
                consecutive,
                threshold = self.threshold,
                "A10 unreachable for {consecutive} consecutive plays"
            );
        } else {
            tracing::debug!(
                target: "eq",
                host = %host,
                consecutive,
                "A10 EQ apply failed"
            );
        }
    }
}

/// Apply the EQ and record the outcome against the reachability counter.
/// A no-op (and NOT a recorded failure) when the config is inactive.
pub async fn apply_eq_recording(cfg: &EqConfig, state: &A10State, profile: EqProfile) -> bool {
    if !cfg.active() {
        return false;
    }
    match apply_eq_result(cfg, profile).await {
        Ok(()) => {
            state.record_success().await;
            true
        }
        Err(e) => {
            state.record_failure(&cfg.host, e).await;
            false
        }
    }
}

async fn send_command(
    client: &reqwest::Client,
    scheme: &str,
    host: &str,
    command: &str,
) -> reqwest::Result<()> {
    let host = host.trim().trim_end_matches('/');
    let url = format!("{scheme}://{host}/httpapi.asp?command={command}");
    client.get(&url).send().await?.error_for_status()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn cfg_for(host: String) -> EqConfig {
        EqConfig {
            enabled: true,
            host,
            ..EqConfig::default()
        }
    }

    fn host_of(uri: &str) -> String {
        uri.trim_start_matches("http://").to_string()
    }

    // spec: content-aware-eq/each-bbc-music-station-classifies-as-music
    #[test]
    fn bbc_music_stations_classify_music() {
        for id in [
            "bbc_radio_one",
            "bbc_radio_two",
            "bbc_radio_three",
            "bbc_6music",
            "bbc_1xtra",
            "bbc_asian_network",
        ] {
            assert_eq!(
                classify_bbc(id, BbcContentKind::Live),
                EqProfile::Music,
                "{id}"
            );
        }
    }

    // spec: content-aware-eq/each-bbc-talk-station-classifies-as-speech
    // spec: content-aware-eq/unknown-live-station-defaults-to-speech
    #[test]
    fn bbc_speech_stations_classify_voice() {
        for id in [
            "bbc_radio_fourfm",
            "bbc_radio_four_extra",
            "bbc_radio_five_live",
            "bbc_world_service",
            "something_unknown",
        ] {
            assert_eq!(
                classify_bbc(id, BbcContentKind::Live),
                EqProfile::Voice,
                "{id}"
            );
        }
    }

    // spec: content-aware-eq/bbc-on-demand-always-classifies-as-speech
    #[test]
    fn bbc_on_demand_is_always_voice() {
        // Even a music-station on-demand item defaults to speech.
        assert_eq!(
            classify_bbc("bbc_radio_one", BbcContentKind::OnDemand),
            EqProfile::Voice
        );
    }

    // spec: content-aware-eq/spotify-podcasts-are-speech-music-otherwise
    #[test]
    fn spotify_podcasts_are_voice_music_otherwise() {
        assert_eq!(classify_spotify(&ContextKind::Show), EqProfile::Voice);
        assert_eq!(classify_spotify(&ContextKind::Episode), EqProfile::Voice);
        for k in [
            ContextKind::Track,
            ContextKind::Album,
            ContextKind::Playlist,
            ContextKind::Artist,
        ] {
            assert_eq!(classify_spotify(&k), EqProfile::Music, "{k:?}");
        }
    }

    #[test]
    fn preset_names_percent_encode_in_eqload() {
        // Guards the query we put on the wire for names with spaces / '&' / '-'.
        assert_eq!(
            utf8_percent_encode("Spoken Word", NON_ALPHANUMERIC).to_string(),
            "Spoken%20Word"
        );
        assert_eq!(
            utf8_percent_encode("R&B", NON_ALPHANUMERIC).to_string(),
            "R%26B"
        );
    }

    #[test]
    fn inactive_when_disabled_or_no_host() {
        assert!(!EqConfig::default().active());
        // enabled but no host → still off.
        assert!(!cfg_for(String::new()).active());
        // host but disabled → still off.
        assert!(!EqConfig {
            enabled: false,
            host: "x".into(),
            ..EqConfig::default()
        }
        .active());
        assert!(cfg_for("audio-pro".into()).active());
    }

    #[tokio::test]
    async fn apply_eq_sends_eqon_then_eqload() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/httpapi.asp"))
            .and(query_param("command", "EQOn"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
            .expect(1)
            .mount(&server)
            .await;
        // wiremock decodes %20 → space when matching query_param values.
        Mock::given(method("GET"))
            .and(path("/httpapi.asp"))
            .and(query_param("command", "EQLoad:Spoken Word"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{\"status\":\"OK\"}"))
            .expect(1)
            .mount(&server)
            .await;

        // wiremock serves plain HTTP, so the HTTPS attempt fails the TLS
        // handshake and apply_eq falls back to HTTP — exercising the
        // https→http fallback as well as the EQOn→EQLoad ordering.
        let cfg = cfg_for(host_of(&server.uri()));
        let ok = apply_eq(&cfg, EqProfile::Voice).await;
        assert!(ok);
    }

    #[tokio::test]
    async fn apply_eq_inactive_is_noop() {
        let cfg = EqConfig::default(); // disabled
        let ok = apply_eq(&cfg, EqProfile::Music).await;
        assert!(!ok);
    }

    // spec: content-aware-eq/a-skipped-apply-is-not-evidence
    #[tokio::test]
    async fn inactive_config_never_records_a_failure() {
        // A play we never attempted says nothing about the speaker's
        // reachability — it must not push /health towards "unreachable".
        let state = A10State::new(1);
        let applied = apply_eq_recording(&EqConfig::default(), &state, EqProfile::Music).await;
        assert!(!applied);
        let snap = state.snapshot().await;
        assert_eq!(snap.consecutive_failures, 0);
        assert!(snap.reachable);
        assert!(snap.last_error.is_none());
    }

    #[tokio::test]
    async fn apply_eq_unreachable_host_returns_false_not_panic() {
        // Port 1 → connection refused on both https and http; best-effort
        // must swallow it and report false (never panic).
        let cfg = cfg_for("127.0.0.1:1".into());
        let ok = apply_eq(&cfg, EqProfile::Music).await;
        assert!(!ok);
    }

    // spec: content-aware-eq/https-is-preferred-with-http-fallback
    #[tokio::test]
    async fn self_signed_https_speaker_is_used_without_http_fallback() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_rustls::rustls::pki_types::pem::PemObject;
        use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
        use tokio_rustls::rustls::ServerConfig;
        use tokio_rustls::TlsAcceptor;

        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(include_bytes!("../tests/fixtures/tls/self-signed-cert.pem"))
                .collect::<Result<_, _>>()
                .unwrap();
        let key = PrivateKeyDer::from_pem_slice(include_bytes!(
            "../tests/fixtures/tls/self-signed-key.pem"
        ))
        .unwrap();
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let tls_cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // Request lines served over TLS, and count of connections that were
        // NOT a TLS handshake (i.e. a plain-HTTP fallback attempt).
        let tls_requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let plain_conns: Arc<Mutex<u32>> = Arc::default();
        let (reqs, plain) = (tls_requests.clone(), plain_conns.clone());
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else { break };
                let (acceptor, reqs, plain) = (acceptor.clone(), reqs.clone(), plain.clone());
                tokio::spawn(async move {
                    let mut first = [0u8; 1];
                    if sock.peek(&mut first).await.ok() != Some(1) {
                        return;
                    }
                    if first[0] != 0x16 {
                        *plain.lock().unwrap() += 1;
                        return;
                    }
                    let Ok(mut tls) = acceptor.accept(sock).await else { return };
                    let mut buf = vec![0u8; 4096];
                    let n = tls.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(line) = text.lines().next() {
                        reqs.lock().unwrap().push(line.to_string());
                    }
                    let _ = tls
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
                        .await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        let cfg = cfg_for(addr.to_string());
        let ok = apply_eq(&cfg, EqProfile::Voice).await;

        assert!(ok, "apply over self-signed HTTPS must succeed");
        assert_eq!(*plain_conns.lock().unwrap(), 0, "must not fall back to HTTP");
        let reqs = tls_requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert!(reqs[0].contains("command=EQOn"), "{reqs:?}");
        assert!(reqs[1].contains("command=EQLoad:"), "{reqs:?}");
    }
}
