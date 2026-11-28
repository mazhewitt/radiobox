//! Which on-demand ranker runs, how it is called, and what the Kev rank
//! events log (openspec change `kev-ranker`, design D3, D6 and D7).
//!
//! `RADIOBOX_RANKER_BACKEND` picks Gemma (the code default while the change
//! lands) or Kev. Read once at boot into `SubsystemConfig::ranker`. There is no
//! fallback from Kev to Gemma at run time: a Kev failure takes the same
//! no-opinion paths a Gemma failure always did.
//!
//! Tests: `src/ranker_backend_tests.rs` and
//! `tests/content_resolution_kev_ranker.rs`.

use std::time::Duration;

use radiobox_voice::kev::{KevConfig, KevRanker};
use radiobox_voice::ranker::{rank_candidates, RankResult};
use radiobox_voice::VoiceConfig;

use crate::config::subsystems::EnvLookup;
use crate::ranker_bands::{Band, RankerBands};
use crate::ranking::{Candidate, RankDecision};

/// The ranker the on-demand path calls.
#[derive(Debug, Clone, PartialEq)]
pub enum RankerBackend {
    /// Today's Gemma call through Ollama: a pick plays at any score.
    Gemma,
    /// Kev-4B, banded by its top probability.
    Kev(KevSettings),
}

/// Kev settings (design D7).
#[derive(Debug, Clone, PartialEq)]
pub struct KevSettings {
    /// `RADIOBOX_KEV_URL`.
    pub url: String,
    /// `RADIOBOX_KEV_TIMEOUT_MS`, per attempt.
    pub timeout: Duration,
    /// `RADIOBOX_KEV_PLAY_AT` / `RADIOBOX_KEV_ASK_AT`.
    pub bands: RankerBands,
    /// `RADIOBOX_KEV_TEMPERATURE`: the temperature Kev must serve at. Stored
    /// here; the liveness probe compares it with the served value.
    pub temperature: f64,
}

/// `RADIOBOX_KEV_TEMPERATURE` when unset: the checkpoint's fitted 2.406…,
/// rounded (design D7).
pub const DEFAULT_KEV_TEMPERATURE: f64 = 2.41;

impl RankerBackend {
    /// Parse the ranker settings.
    ///
    /// Errors (a boot error) on an unknown backend name, or on `kev` with no
    /// `RADIOBOX_KEV_URL`. A bad timeout or temperature falls back to its
    /// default with a warning; bad bands fall back as `RankerBands::from_lookup`
    /// says.
    pub fn from_lookup(get: EnvLookup<'_>) -> anyhow::Result<Self> {
        let backend = get("RADIOBOX_RANKER_BACKEND")
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_default();
        match backend.as_str() {
            "" | "gemma" => Ok(RankerBackend::Gemma),
            "kev" => {
                let url = get("RADIOBOX_KEV_URL")
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "RADIOBOX_RANKER_BACKEND=kev needs RADIOBOX_KEV_URL (the Kev service URL)"
                        )
                    })?;
                Ok(RankerBackend::Kev(KevSettings {
                    url,
                    timeout: kev_timeout_from(get),
                    bands: RankerBands::from_lookup(get),
                    temperature: kev_temperature_from(get),
                }))
            }
            other => anyhow::bail!("RADIOBOX_RANKER_BACKEND='{other}' is not one of: gemma, kev"),
        }
    }
}

fn kev_timeout_from(get: EnvLookup<'_>) -> Duration {
    let raw = get("RADIOBOX_KEV_TIMEOUT_MS");
    match raw.as_deref().map(|v| v.trim().parse::<u64>()) {
        None => radiobox_voice::kev::KEV_DEFAULT_TIMEOUT,
        Some(Ok(ms)) if ms > 0 => Duration::from_millis(ms),
        Some(_) => {
            tracing::warn!(value = ?raw, "invalid RADIOBOX_KEV_TIMEOUT_MS; using 1000");
            radiobox_voice::kev::KEV_DEFAULT_TIMEOUT
        }
    }
}

fn kev_temperature_from(get: EnvLookup<'_>) -> f64 {
    let raw = get("RADIOBOX_KEV_TEMPERATURE");
    match raw.as_deref().map(|v| v.trim().parse::<f64>()) {
        None => DEFAULT_KEV_TEMPERATURE,
        Some(Ok(t)) if t.is_finite() && t > 0.0 => t,
        Some(_) => {
            tracing::warn!(
                value = ?raw,
                "invalid RADIOBOX_KEV_TEMPERATURE; using {DEFAULT_KEV_TEMPERATURE}"
            );
            DEFAULT_KEV_TEMPERATURE
        }
    }
}

/// What one ranker call came back with, and what its rank event needs.
pub(crate) struct RankerCall {
    pub(crate) ranked: anyhow::Result<RankResult>,
    /// The bands to classify `ranked` with. The defaults for Gemma, which
    /// reports no probability, so they never apply to it.
    pub(crate) bands: RankerBands,
    /// `Some` on the Kev backend only: the Gemma rank events stay exactly as
    /// they were (a Loki contract), so `ranker` is absent from them.
    pub(crate) kev: Option<KevLog>,
}

/// The Kev part of a rank event.
pub(crate) struct KevLog {
    /// Kev's answer; `None` when Kev could not be reached or its reply was
    /// malformed, so the event carries no `ranker_choice`/`_p`/`_band`.
    answer: Option<KevAnswer>,
    /// What was wrong with a malformed reply. Logged as `ollama_err`, the
    /// attribute the unreachable path already uses for its reason, so one
    /// query finds both.
    invalid_reason: Option<String>,
}

struct KevAnswer {
    /// The title Kev chose, or `none`.
    choice: String,
    /// Logged with `Display` (`0.5515`): as a tracing float an `f32` widens to
    /// `0.5515000224113464`.
    p: f32,
    band: Band,
}

/// Rank `titles` against `query` with the configured backend.
pub(crate) async fn rank(backend: &RankerBackend, query: &str, titles: &[&str]) -> RankerCall {
    match backend {
        RankerBackend::Gemma => RankerCall {
            ranked: rank_candidates(query, titles, &VoiceConfig::default()).await,
            bands: RankerBands::default(),
            kev: None,
        },
        RankerBackend::Kev(kev) => {
            let explained = match KevRanker::new(&KevConfig {
                base_url: kev.url.clone(),
                timeout: kev.timeout,
            }) {
                Ok(ranker) => ranker.rank_explained(query, titles).await,
                Err(err) => Err(err),
            };
            let (ranked, invalid_reason) = match explained {
                Ok((ranked, reason)) => (Ok(ranked), reason),
                Err(err) => (Err(err), None),
            };
            let answer = match &ranked {
                Ok(RankResult::Picked {
                    index,
                    confidence: Some(p),
                    ..
                }) => Some(KevAnswer {
                    choice: titles[*index].to_string(),
                    p: *p,
                    band: kev.bands.band(*p),
                }),
                Ok(RankResult::NoMatch {
                    confidence: Some(p),
                }) => Some(KevAnswer {
                    choice: "none".to_string(),
                    p: *p,
                    band: Band::Refuse,
                }),
                _ => None,
            };
            RankerCall {
                ranked,
                bands: kev.bands,
                kev: Some(KevLog {
                    answer,
                    invalid_reason,
                }),
            }
        }
    }
}

// The Kev rank events. Same target, message and leading fields as the Gemma
// events in `on_demand.rs`, so every Loki query over `on-demand ranked` and
// `rank_path` reads both; `ranker` and the answer fields come before `query`.
// `llm_reason` is Gemma's free text and is not on these lines; `ollama_err`
// keeps its name as the ranker failure reason, which is what the
// `rank-fallback` runbook tells the reader to look at.
const TARGET: &str = "radiobox_orchestrator::on_demand";

impl KevLog {
    /// "on-demand ranked: candidate selected", from the Kev backend.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn selected(
        &self,
        rank_path: &str,
        c: &Candidate,
        chosen_index: usize,
        below_min_plausible: bool,
        confirm_trigger: &str,
        ollama_err: &Option<String>,
        query: &str,
    ) {
        match &self.answer {
            Some(a) => tracing::info!(
                target: TARGET,
                rank_path,
                chosen_programme_id = %c.programme_id,
                chosen_title = %c.title,
                chosen_index,
                below_min_plausible,
                confirm_trigger,
                ranker = "kev",
                ranker_choice = %a.choice,
                ranker_p = %a.p,
                ranker_band = a.band.as_str(),
                ollama_err = ?ollama_err,
                query = %query,
                "on-demand ranked: candidate selected"
            ),
            None => tracing::info!(
                target: TARGET,
                rank_path,
                chosen_programme_id = %c.programme_id,
                chosen_title = %c.title,
                chosen_index,
                below_min_plausible,
                confirm_trigger,
                ranker = "kev",
                ollama_err = ?ollama_err,
                query = %query,
                "on-demand ranked: candidate selected"
            ),
        }
    }

    /// "on-demand ranked: refused as unknown_entity", from the Kev backend.
    pub(crate) fn refused(
        &self,
        rank_path: &str,
        below_min_plausible: bool,
        ollama_err: &Option<String>,
        query: &str,
    ) {
        let ollama_err = &self.invalid_reason.clone().or_else(|| ollama_err.clone());
        match &self.answer {
            Some(a) => tracing::info!(
                target: TARGET,
                rank_path,
                below_min_plausible,
                ranker = "kev",
                ranker_choice = %a.choice,
                ranker_p = %a.p,
                ranker_band = a.band.as_str(),
                ollama_err = ?ollama_err,
                query = %query,
                "on-demand ranked: refused as unknown_entity"
            ),
            None => tracing::info!(
                target: TARGET,
                rank_path,
                below_min_plausible,
                ranker = "kev",
                ollama_err = ?ollama_err,
                query = %query,
                "on-demand ranked: refused as unknown_entity"
            ),
        }
    }
}

tokio::task_local! {
    /// The candidate id a `PickFrom` answer named, for the turn it re-enters.
    static ANSWERED: Option<String>;
}

/// Run `fut` (a BBC audio resolution) knowing the user answered a `PickFrom`
/// with candidate `id` (`OrchestratorContext::follow_up_candidate_id`).
pub(crate) async fn with_answered_candidate<F: std::future::Future>(
    id: Option<String>,
    fut: F,
) -> F::Output {
    ANSWERED.scope(id, fut).await
}

/// An answer to the ranker's question skips the ranker (design "Decided
/// 2026-11-24" item 2, task 5.7): when this turn answers a `PickFrom` and the
/// answered id is a candidate the resolver returned again (by `programme_id`),
/// that candidate is the pick, and the ranker is not asked. Without this, a
/// mid-band Kev answer on the answer turn would refuse, because a follow-up
/// turn cannot open a second window.
///
/// Only where the ranker would otherwise run (`LlmNeeded`): a deterministic
/// clear keeps its fast path and its log line. An id the resolver no longer
/// returns is ranked like any follow-up turn. Kev backend only: the Gemma
/// backend keeps today's semantics, which the rollback setting promises.
pub(crate) fn answered_pick(
    backend: &RankerBackend,
    candidates: &[Candidate],
    decision: &RankDecision,
    query: &str,
) -> Option<Candidate> {
    if !matches!(backend, RankerBackend::Kev(_))
        || !matches!(decision, RankDecision::LlmNeeded { .. })
    {
        return None;
    }
    let id = ANSWERED.try_with(Clone::clone).ok().flatten()?;
    let pick = candidates.iter().find(|c| c.programme_id == id)?;
    // Not an `on-demand ranked` event: no ranking happened, and the rank
    // events' counts feed the ranker-health alert.
    tracing::info!(
        chosen_programme_id = %pick.programme_id,
        chosen_title = %pick.title,
        query = %query,
        "on-demand answer: the user's choice plays without asking the ranker"
    );
    Some(pick.clone())
}

#[cfg(test)]
#[path = "ranker_backend_tests.rs"]
mod tests;
