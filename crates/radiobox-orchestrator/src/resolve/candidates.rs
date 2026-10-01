use radiobox_common::types::ResolvedContent;
use serde::Deserialize;

use crate::config::Config;

use super::envelopes::{PlaybackEnvelope, ResolveResponse};
use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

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

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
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
        /// The resolver echoes the query; unused here, declared so the
        /// contract conformance test keeps this type and the wire in step.
        #[serde(default)]
        #[allow(dead_code)]
        query: Option<String>,
        candidates: Vec<crate::ranking::Candidate>,
    }

    let parsed: CandidatesResponse = serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse candidates response: {e}"))
    })?;

    Ok(parsed.candidates)
}

/// Body for the shared `/resolve/chosen` + `/play/chosen` schema: the candidate
/// verbatim, plus `episode_pid` **only** when one was asked for. The resolver
/// schema is `additionalProperties: false`, so an absent pid must leave the body
/// byte-identical to what the orchestrator sent before this capability.
fn chosen_body(
    candidate: &crate::ranking::Candidate,
    episode_pid: Option<&str>,
) -> serde_json::Value {
    let mut body = serde_json::to_value(candidate).unwrap_or_else(|_| serde_json::json!({}));
    if let (Some(pid), Some(obj)) = (episode_pid, body.as_object_mut()) {
        obj.insert(
            "episode_pid".to_string(),
            serde_json::Value::String(pid.to_string()),
        );
    }
    body
}

/// POST /resolve/chosen — resolve a pre-selected candidate to stream URL.
///
/// The orchestrator calls this after ranking to get the VPID + playable URL.
pub async fn resolve_chosen(
    cfg: &Config,
    candidate: &crate::ranking::Candidate,
    episode_pid: Option<&str>,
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

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&chosen_body(candidate, episode_pid))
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
    episode_pid: Option<&str>,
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
            programme_id: None,
            episode_pid: None,
            error: None,
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/play/chosen", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&chosen_body(candidate, episode_pid))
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

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::super::testutil::test_config;
    use super::*;

    fn candidate() -> crate::ranking::Candidate {
        crate::ranking::Candidate {
            programme_id: "b006qshd".to_string(),
            title: "More or Less".to_string(),
            href: "/sounds/play/b006qshd".to_string(),
            source: Some("tier1".to_string()),
            score: Some(0.5),
            phonetic: false,
        }
    }

    fn playing_body() -> Value {
        json!({ "state": "playing", "title": "More or Less", "source": "tier1" })
    }

    #[tokio::test]
    async fn play_chosen_sends_episode_pid_alongside_the_candidate_fields() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play/chosen"))
            .and(body_json(json!({
                "programme_id": "b006qshd",
                "title": "More or Less",
                "href": "/sounds/play/b006qshd",
                "source": "tier1",
                "score": 0.5,
                "episode_pid": "m0016abc"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(playing_body()))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let envelope = play_chosen(&cfg, &candidate(), Some("m0016abc"))
            .await
            .expect("play/chosen should succeed");

        assert_eq!(envelope.state, "playing");
    }

    #[tokio::test]
    async fn play_chosen_omits_the_episode_pid_key_entirely_when_none() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play/chosen"))
            // The resolver schema is `additionalProperties: false` and an old
            // resolver 400s on unknown fields: the key must be *absent*, not null.
            .and(|req: &Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
                body.as_object()
                    .map(|o| !o.contains_key("episode_pid"))
                    .unwrap_or(false)
            })
            .and(body_json(json!({
                "programme_id": "b006qshd",
                "title": "More or Less",
                "href": "/sounds/play/b006qshd",
                "source": "tier1",
                "score": 0.5
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(playing_body()))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let envelope = play_chosen(&cfg, &candidate(), None)
            .await
            .expect("play/chosen without an episode pid should succeed");

        assert_eq!(envelope.state, "playing");
    }

    #[tokio::test]
    async fn resolve_chosen_omits_the_episode_pid_key_entirely_when_none() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/resolve/chosen"))
            .and(|req: &Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
                body.as_object()
                    .map(|o| !o.contains_key("episode_pid"))
                    .unwrap_or(false)
            })
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tier": "tier1",
                "title": "More or Less",
                "stream_url": "https://example.invalid/latest.mp3"
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let resolved = resolve_chosen(&cfg, &candidate(), None)
            .await
            .expect("resolve/chosen should succeed");

        assert_eq!(resolved.stream_url, "https://example.invalid/latest.mp3");
    }

    #[tokio::test]
    async fn resolve_chosen_sends_episode_pid_when_some() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/resolve/chosen"))
            .and(body_json(json!({
                "programme_id": "b006qshd",
                "title": "More or Less",
                "href": "/sounds/play/b006qshd",
                "source": "tier1",
                "score": 0.5,
                "episode_pid": "m0016abc"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tier": "tier1",
                "title": "More or Less",
                "stream_url": "https://example.invalid/older.mp3"
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let resolved = resolve_chosen(&cfg, &candidate(), Some("m0016abc"))
            .await
            .expect("resolve/chosen with an episode pid should succeed");

        assert_eq!(resolved.stream_url, "https://example.invalid/older.mp3");
    }

    #[tokio::test]
    async fn play_chosen_parses_programme_and_episode_pid_from_the_envelope() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/play/chosen"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "More or Less",
                "source": "tier1",
                "programme_id": "b006qshd",
                "episode_pid": "m0016abc"
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let envelope = play_chosen(&cfg, &candidate(), Some("m0016abc"))
            .await
            .expect("play/chosen should succeed");

        assert_eq!(envelope.programme_id.as_deref(), Some("b006qshd"));
        assert_eq!(envelope.episode_pid.as_deref(), Some("m0016abc"));
    }
}
