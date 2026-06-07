//! Content-aware speaker EQ for the AudioPro A10 MkII.
//!
//! The A10 plays our audio over the 3.5mm analog line-in (the `direct-48k`
//! XVF DAC feed), but its EQ is controlled out-of-band over the LinkPlay
//! HTTP API (`http://<host>/httpapi.asp?command=...`). Verified that
//! `EQLoad:<preset>` reports `source_name:auxIn` — i.e. the preset shapes the
//! line-in we feed it, which is what makes this worth doing.
//!
//! On every successful play the orchestrator classifies the content as
//! [`EqProfile::Music`] or [`EqProfile::Voice`] and, when the profile changes,
//! switches the A10 to the matching preset (default `Dance` / `Spoken Word`)
//! so spoken stations like Radio 4 stop sounding muffled under a music curve.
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

/// Deployment config for the A10 EQ side effect. Self-contained (read straight
/// from env in [`EqConfig::from_env`]) so it stays off the ~30-site `Config`
/// literal surface. Disabled by default — only the Pi host turns it on.
#[derive(Debug, Clone)]
pub struct EqConfig {
    pub enabled: bool,
    /// Bare host (or host:port) of the A10, e.g. `audio-pro.aduki.co.uk`.
    pub host: String,
    pub music_preset: String,
    pub voice_preset: String,
    pub timeout: Duration,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            music_preset: "Dance".to_string(),
            voice_preset: "Spoken Word".to_string(),
            timeout: Duration::from_millis(2000),
        }
    }
}

impl EqConfig {
    pub fn from_env() -> Self {
        let d = Self::default();
        let enabled = std::env::var("RADIOBOX_A10_EQ_ENABLED")
            .map(|v| {
                matches!(
                    v.trim().to_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(d.enabled);
        let host = std::env::var("RADIOBOX_A10_EQ_HOST").unwrap_or(d.host);
        let music_preset = std::env::var("RADIOBOX_A10_EQ_MUSIC_PRESET")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(d.music_preset);
        let voice_preset = std::env::var("RADIOBOX_A10_EQ_VOICE_PRESET")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(d.voice_preset);
        let timeout = std::env::var("RADIOBOX_A10_EQ_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n > 0)
            .map(Duration::from_millis)
            .unwrap_or(d.timeout);
        Self {
            enabled,
            host,
            music_preset,
            voice_preset,
            timeout,
        }
    }

    /// True when the feature is on AND a host is configured. A no-host
    /// "enabled" config is treated as off so callers can skip the spawn.
    pub fn active(&self) -> bool {
        self.enabled && !self.host.trim().is_empty()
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

/// Whether a profile change warrants re-sending the EQ command. Pure so the
/// dedupe rule is testable apart from the `ServerState` lock plumbing.
pub fn needs_apply(last: Option<EqProfile>, next: EqProfile) -> bool {
    last != Some(next)
}

/// Schemes tried in order. The A10 runs `securemode=1` (`security: https/2.0`)
/// and consistently serves the API on HTTPS :443 with a self-signed cert; its
/// plain HTTP :80 is only intermittently up. We try HTTPS first and fall back
/// to HTTP so either firmware/state works. The first scheme whose `EQOn` lands
/// is reused for the `EQLoad`.
const EQ_SCHEMES: [&str; 2] = ["https", "http"];

/// Send `EQOn` then `EQLoad:<preset>` to the A10. Best-effort: returns `true`
/// only when both succeed, `false` on any failure (logged, never propagated).
/// `EQOn` is re-sent every change so the EQ re-arms after an A10 power-cycle
/// (it ships globally OFF, in which case a loaded preset does nothing).
///
/// Builds its own client (the A10's cert is self-signed, so cert verification
/// is disabled for this host only — never the shared orchestrator client).
pub async fn apply_eq(cfg: &EqConfig, profile: EqProfile) -> bool {
    if !cfg.active() {
        return false;
    }
    let client = match reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(cfg.timeout)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(target: "eq", error = %e, "A10 EQ client build failed");
            return false;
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
                    return false;
                }
                tracing::info!(target: "eq", scheme, ?profile, preset, "A10 EQ applied");
                return true;
            }
            Err(e) => {
                tracing::debug!(target: "eq", scheme, error = %e, "A10 EQOn attempt failed");
            }
        }
    }
    tracing::warn!(target: "eq", host = %cfg.host, "A10 unreachable on https and http");
    false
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

    #[test]
    fn bbc_on_demand_is_always_voice() {
        // Even a music-station on-demand item defaults to speech.
        assert_eq!(
            classify_bbc("bbc_radio_one", BbcContentKind::OnDemand),
            EqProfile::Voice
        );
    }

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
    fn needs_apply_dedupes_same_profile() {
        assert!(needs_apply(None, EqProfile::Music));
        assert!(needs_apply(Some(EqProfile::Voice), EqProfile::Music));
        assert!(!needs_apply(Some(EqProfile::Music), EqProfile::Music));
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

    #[tokio::test]
    async fn apply_eq_unreachable_host_returns_false_not_panic() {
        // Port 1 → connection refused on both https and http; best-effort
        // must swallow it and report false (never panic).
        let cfg = cfg_for("127.0.0.1:1".into());
        let ok = apply_eq(&cfg, EqProfile::Music).await;
        assert!(!ok);
    }
}
