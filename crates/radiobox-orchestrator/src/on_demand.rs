use std::sync::Arc;
use std::time::Duration;

use radiobox_voice::ranker::rank_candidates;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

use crate::http::{map_resolve_error, record_playback_envelope, AppError};
use crate::ranking::{select, Candidate, RankDecision, Thresholds};
use crate::resolve;
use crate::server::ServerState;

const SEARCHING_ANNOUNCE_AFTER: Duration = Duration::from_millis(1500);

pub(crate) fn ranking_enabled() -> bool {
    std::env::var("RADIOBOX_ON_DEMAND_RANKING")
        .map(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "on" | "yes"
            )
        })
        .unwrap_or(false)
}

pub(crate) async fn execute(
    state: &Arc<ServerState>,
    tool: &str,
    name: &str,
    heard_text: Option<String>,
) -> Result<Value, AppError> {
    let cfg = state.config.as_ref();

    // Race the resolver fetch against a short timer. Catalog short-circuit lands in
    // ~1s; the merged Tier 1 + Tier 3 path takes 5–15s. If the timer fires first,
    // announce "Searching" so the user knows the slow path is running.
    let fetch = resolve::fetch_candidates(cfg, name);
    tokio::pin!(fetch);
    let candidates = tokio::select! {
        result = &mut fetch => result,
        _ = tokio::time::sleep(SEARCHING_ANNOUNCE_AFTER) => {
            if let Some(tts) = state.tts_client.clone() {
                tokio::spawn(async move {
                    if let Err(err) = tts.speak("Searching").await {
                        tracing::debug!(?err, "TTS searching announcement failed");
                    }
                });
            }
            fetch.await
        }
    }
    .map_err(|err| map_resolve_error(tool, err))?;

    let thresholds = Thresholds::default();
    let decision = select(&candidates, name, &thresholds);

    let chosen: Candidate = match decision {
        RankDecision::DeterministicClear(i) => {
            let c = &candidates[i];
            tracing::info!(
                rank_path = "deterministic_clear",
                chosen_programme_id = %c.programme_id,
                chosen_title = %c.title,
                query = %name,
                "on-demand ranked: deterministic clear"
            );
            c.clone()
        }

        RankDecision::LowConfidence => {
            tracing::info!(
                rank_path = "low_confidence",
                query = %name,
                candidate_count = candidates.len(),
                "on-demand ranked: low confidence — no candidates above MIN_PLAUSIBLE"
            );
            return Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!("No confident match for on-demand query: {name}"),
            });
        }

        RankDecision::LlmNeeded(plausible_indices) => {
            let plausible: Vec<&Candidate> =
                plausible_indices.iter().map(|&i| &candidates[i]).collect();
            let titles: Vec<&str> = plausible.iter().map(|c| c.title.as_str()).collect();
            let voice_cfg = VoiceConfig::default();

            match rank_candidates(name, &titles, &voice_cfg).await {
                Ok(Some(llm_idx)) => {
                    let c = plausible[llm_idx];
                    tracing::info!(
                        rank_path = "llm_ranked",
                        chosen_programme_id = %c.programme_id,
                        chosen_title = %c.title,
                        llm_index = llm_idx,
                        query = %name,
                        "on-demand ranked: LLM selected candidate"
                    );
                    c.clone()
                }
                Ok(None) => {
                    tracing::info!(
                        rank_path = "llm_none",
                        query = %name,
                        "on-demand ranked: LLM returned null — treating as unknown_entity"
                    );
                    return Err(AppError::UnknownEntity {
                        tool: tool.to_string(),
                        message: format!("LLM could not identify a confident match for: {name}"),
                    });
                }
                Err(err) => {
                    tracing::warn!(
                        rank_path = "fallback_deterministic",
                        query = %name,
                        ollama_err = %err,
                        "on-demand ranked: Ollama failed, falling back to top deterministic candidate"
                    );
                    plausible[0].clone()
                }
            }
        }
    };

    let envelope = resolve::play_chosen(cfg, &chosen)
        .await
        .map_err(|err| map_resolve_error(tool, err))?;

    record_playback_envelope(state, tool, &envelope).await;
    // Ranked on-demand is always BBC on-demand content.
    crate::http::record_last_bbc(
        state,
        &radiobox_common::types::ContentType::Audio,
        name,
        &envelope,
    )
    .await;

    // Best-effort: ranked on-demand is always BBC speech content.
    state
        .apply_content_eq(crate::eq::classify_bbc(
            name,
            crate::server::BbcContentKind::OnDemand,
        ))
        .await;

    Ok(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": name,
        "chosen_programme_id": chosen.programme_id,
    }))
}
