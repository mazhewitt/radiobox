use radiobox_common::types::ResolvedContent;
use serde::Deserialize;

use crate::config::Config;

use super::envelopes::{PlaybackEnvelope, ResolveResponse};
use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, vm_client};

/// POST /resolve/candidates — fetch ranked candidate list from the resolver.
///
/// Returns `(query, candidates)` where candidates are
/// `{ programme_id, title, href, score }` — `score` is the resolver's canonical
/// deterministic score, consumed verbatim by `ranking::select`.
pub async fn fetch_candidates(
    cfg: &Config,
    name: &str,
) -> Result<Vec<crate::ranking::Candidate>, ResolverError> {
    if cfg.dry_run {
        return Ok(vec![crate::ranking::Candidate {
            programme_id: "dry-run-id".to_string(),
            title: name.to_string(),
            href: format!("/sounds/play/dry-run-id"),
            source: None,
            score: Some(1.0),
            phonetic: false,
        }]);
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve/candidates", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(&serde_json::json!({ "name": name }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    #[derive(Deserialize)]
    struct CandidatesResponse {
        candidates: Vec<crate::ranking::Candidate>,
    }

    let parsed: CandidatesResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse candidates response: {e}"))
    })?;

    Ok(parsed.candidates)
}

/// POST /resolve/chosen — resolve a pre-selected candidate to stream URL.
///
/// The orchestrator calls this after ranking to get the VPID + playable URL.
pub async fn resolve_chosen(
    cfg: &Config,
    candidate: &crate::ranking::Candidate,
) -> Result<ResolvedContent, ResolverError> {
    if cfg.dry_run {
        return Ok(ResolvedContent {
            content_type: radiobox_common::types::ContentType::Audio,
            title: candidate.title.clone(),
            stream_url: format!("http://dry-run.invalid/{}", candidate.programme_id),
            tier: radiobox_common::types::Tier::Browser,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve/chosen", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(candidate)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    let resp_body: ResolveResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse resolve/chosen response: {e}"))
    })?;

    Ok(ResolvedContent {
        content_type: radiobox_common::types::ContentType::Audio,
        title: resp_body.title,
        stream_url: resp_body.stream_url,
        tier: match resp_body.tier.as_str() {
            "tier1" => radiobox_common::types::Tier::Rss,
            "tier2" => radiobox_common::types::Tier::BbcApi,
            _ => radiobox_common::types::Tier::Browser,
        },
    })
}

/// POST /play/chosen — resolve a pre-selected candidate and start playback.
///
/// Used by the orchestrator's ranked on-demand path after candidate selection.
pub async fn play_chosen(
    cfg: &Config,
    candidate: &crate::ranking::Candidate,
) -> Result<PlaybackEnvelope, ResolverError> {
    if cfg.dry_run {
        return Ok(PlaybackEnvelope {
            state: "playing".to_string(),
            title: Some(candidate.title.clone()),
            tier: None,
            source: Some("tier3".to_string()),
            position_s: None,
            duration_s: None,
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/play/chosen", resolver_base(cfg));

    let resp = client
        .post(&url)
        .json(candidate)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse play/chosen response: {e}"))
    })
}
