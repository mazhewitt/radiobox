//! The ranker liveness probe against the Kev backend (openspec change
//! `kev-ranker`, design D6, tasks 6.1 and 6.2).
//!
//! Per probe tick, two calls:
//!
//! 1. `GET {url}/v1/models`: Kev's served temperature, `models[0].temperature`.
//!    It must equal `RADIOBOX_KEV_TEMPERATURE` within [`TEMPERATURE_TOLERANCE`],
//!    because the bands were cut on probabilities at that temperature. This
//!    check runs only here, on the probe schedule, never on a turn.
//! 2. One ranking call with [`PROBE_QUERY`] over [`PROBE_CANDIDATES`] through
//!    the same [`KevRanker`] a turn uses. A title at any probability is healthy.
//!
//! Both calls run every tick; every failure found is in the reason, joined with
//! `"; "`. The result has the Gemma probe's shape, so `/health.ranker` and the
//! `ranker-probe-degraded` alert read it unchanged.
//!
//! Tests: `src/ranker_probe_kev_tests.rs`, and the log lines in
//! `tests/content_resolution_kev_probe_log.rs`.

use radiobox_voice::kev::{KevConfig, KevRanker};
use radiobox_voice::ranker::RankResult;
use radiobox_voice::VoiceConfig;

use crate::ranker_backend::{KevSettings, RankerBackend};
use crate::ranker_probe::{probe_once, RankerProbeResult, PROBE_CANDIDATES, PROBE_QUERY};

/// How far the served temperature may sit from the configured one: the server
/// reports 2.406050072164233, the setting says 2.41 (design D7).
pub const TEMPERATURE_TOLERANCE: f64 = 0.01;

/// Run the ranker probe on the configured backend. Gemma is exactly
/// [`probe_once`] with the Ollama config.
pub async fn probe_backend_once(backend: &RankerBackend, cfg: &VoiceConfig) -> RankerProbeResult {
    match backend {
        RankerBackend::Gemma => probe_once(cfg).await,
        RankerBackend::Kev(kev) => probe_kev_once(kev).await,
    }
}

/// One Kev probe: the served temperature, then one ranking call. Both run;
/// the reason lists every failure.
pub async fn probe_kev_once(kev: &KevSettings) -> RankerProbeResult {
    let mut failures = Vec::new();
    if let Err(reason) = check_temperature(kev).await {
        failures.push(reason);
    }
    match rank_once(kev).await {
        Ok(index) => {
            if failures.is_empty() {
                // The line the `ranker-probe-degraded` alert counts as success:
                // same target and message as the Gemma probe's.
                tracing::info!(
                    target: "ranker_probe",
                    index,
                    ranker = "kev",
                    "ranker liveness probe ok"
                );
            }
        }
        Err(reason) => failures.push(reason),
    }
    if failures.is_empty() {
        RankerProbeResult::healthy()
    } else {
        RankerProbeResult::degraded(failures.join("; "))
    }
}

/// `GET {url}/v1/models` and compare `models[0].temperature` with the setting.
async fn check_temperature(kev: &KevSettings) -> Result<(), String> {
    let url = format!("{}/v1/models", kev.url.trim_end_matches('/'));
    let body: serde_json::Value = async {
        let client = reqwest::Client::builder().timeout(kev.timeout).build()?;
        client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json::<serde_json::Value>()
            .await
    }
    .await
    .map_err(|err| format!("Kev GET {url} unreachable or failing: {err:#}"))?;
    let served = body["models"][0]["temperature"].as_f64().ok_or_else(|| {
        format!("Kev GET {url} returned a malformed body: no models[0].temperature")
    })?;
    if (served - kev.temperature).abs() > TEMPERATURE_TOLERANCE {
        return Err(format!(
            "Kev serves at temperature {served}, but RADIOBOX_KEV_TEMPERATURE is {}: \
             its probabilities do not match the bands",
            kev.temperature
        ));
    }
    Ok(())
}

/// The fixed probe query through the Kev client a turn uses: the picked index,
/// or the degraded reason.
async fn rank_once(kev: &KevSettings) -> Result<usize, String> {
    let ranker = KevRanker::new(&KevConfig {
        base_url: kev.url.clone(),
        timeout: kev.timeout,
    })
    .map_err(|err| format!("ranker unreachable: {err:#}"))?;
    match ranker.rank(PROBE_QUERY, PROBE_CANDIDATES).await {
        Ok(RankResult::Picked { index, .. }) => Ok(index),
        Ok(RankResult::NoMatch { .. }) => Err(format!(
            "ranker reported no match for the unambiguous probe query {PROBE_QUERY:?}"
        )),
        Ok(RankResult::Invalid) => {
            Err("ranker returned a malformed or out-of-range response".to_string())
        }
        Err(err) => Err(format!("ranker unreachable: {err:#}")),
    }
}

#[cfg(test)]
#[path = "ranker_probe_kev_tests.rs"]
mod tests;
