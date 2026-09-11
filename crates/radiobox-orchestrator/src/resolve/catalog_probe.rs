//! `GET /catalog/match?q=` probe client.
//!
//! Task 3.1 of `openspec/changes/provider-routing-index-probe/`. This sits on
//! the latency-critical bare-play routing path, replacing (for the confident
//! case) a ~600ms picker LLM call with an in-memory scan the resolver answers
//! in ~50µs. It is a self-contained unit: the caller (task 3.2, the
//! claim→picker seam in `skills/mod.rs::route`) is not wired up yet.
//!
//! # Why this doesn't return `Result<_, ResolverError>` like its siblings
//!
//! Every other function in this module distinguishes error kinds so the
//! caller can react differently (unknown entity vs. tier exhausted vs.
//! upstream bad). This probe deliberately throws that distinction away:
//! **every failure mode collapses to `None`**, indistinguishable from a
//! confident "no match". That's not laziness — the caller's contract (task
//! 3.2) is "score >= threshold routes directly, anything else including
//! `None` falls through to today's picker path, byte-identical to today".
//! A new orchestrator talking to an old resolver that doesn't yet serve this
//! route gets a 404, and that MUST look exactly like "no match" so voice
//! turns degrade to the existing behaviour instead of erroring. Threading a
//! `Result` through here would just invite a future caller to special-case
//! the error variant and diverge from that contract.
use serde::Deserialize;
use std::time::Duration;

use crate::config::Config;

use super::{resolver_base, with_turn_id_header};

/// Tight timeout for the catalog-match probe. The resolver answers this
/// endpoint from an in-memory scan in ~50µs; a few hundred ms is generous
/// slack for LAN/container overhead while still guaranteeing a slow or wedged
/// resolver can't stall a voice turn waiting on what's meant to be a
/// fast-path optimization.
const PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// A confident catalog match for a bare-play utterance.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogMatch {
    pub pid: String,
    pub title: String,
    pub score: f32,
}

#[derive(Debug, Deserialize)]
struct CatalogMatchBody {
    pid: String,
    title: String,
    score: f32,
}

/// Probe the resolver's catalog-match index for `query`.
///
/// Returns `Some(CatalogMatch)` only on a clean 200 response whose body
/// parses as `{ pid, title, score }`. Every other outcome — 400, 404, 500,
/// a literal JSON `null` body, an unparseable/wrong-shape body, connection
/// refused, or a timeout past [`PROBE_TIMEOUT`] — returns `None`. Callers
/// cannot and must not try to tell these apart (see module docs).
///
/// Deliberately does not log at error level for any of these: a probe miss
/// (including "the resolver is unreachable") is an expected, frequent
/// outcome on the routing path, not an operational problem worth paging on.
pub async fn catalog_match(cfg: &Config, query: &str) -> Option<CatalogMatch> {
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .ok()?;

    let url = format!("{}/catalog/match", resolver_base(cfg));

    let resp = with_turn_id_header(client.get(&url).query(&[("q", query)]))
        .send()
        .await
        .ok()?;

    if !resp.status().is_success() {
        return None;
    }

    let body = resp.text().await.ok()?;
    let parsed: Option<CatalogMatchBody> = serde_json::from_str(&body).ok()?;

    parsed.map(|m| CatalogMatch {
        pid: m.pid,
        title: m.title,
        score: m.score,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::{AsrFallback, Config};

    use super::{catalog_match, CatalogMatch};

    fn test_config(resolver_url: String) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url,
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-catalog-probe-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            satellite_url: "http://127.0.0.1:9".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-catalog-probe-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-catalog-probe-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-no-token.json",
            ),
            lights_config_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-lights.yaml",
            ),
            hue_app_key_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-hue-app-key.json",
            ),
            hue_groups_cache_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-hue-groups.json",
            ),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-reclaim.request",
            ),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-catalog-probe-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        }
    }

    #[tokio::test]
    async fn hit_returns_parsed_match() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "the archers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pid": "b006qpgr",
                "title": "The Archers",
                "score": 0.97
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let result = catalog_match(&cfg, "the archers").await;

        assert_eq!(
            result,
            Some(CatalogMatch {
                pid: "b006qpgr".to_string(),
                title: "The Archers".to_string(),
                score: 0.97,
            })
        );
    }

    #[tokio::test]
    async fn null_body_is_none() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_string("null"))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "billie eilish").await, None);
    }

    #[tokio::test]
    async fn status_400_is_none() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": {"kind": "validation", "message": "q must be a single non-empty query string"}
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "").await, None);
    }

    #[tokio::test]
    async fn status_404_is_none() {
        // The "old resolver that doesn't serve this route" case.
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "the archers").await, None);
    }

    #[tokio::test]
    async fn status_500_is_none() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "the archers").await, None);
    }

    #[tokio::test]
    async fn unparseable_body_is_none() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json at all"))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "the archers").await, None);
    }

    #[tokio::test]
    async fn wrong_shape_body_is_none() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"unexpected": "shape", "no": "pid here"})),
            )
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        assert_eq!(catalog_match(&cfg, "the archers").await, None);
    }

    #[tokio::test]
    async fn connection_refused_is_none() {
        // Nothing is listening on this port.
        let cfg = test_config("http://127.0.0.1:9".to_string());
        assert_eq!(catalog_match(&cfg, "the archers").await, None);
    }

    #[tokio::test]
    async fn timeout_is_none_and_returns_promptly() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"pid": "b1", "title": "x", "score": 1.0}))
                    .set_delay(Duration::from_secs(5)),
            )
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let start = std::time::Instant::now();
        let result = catalog_match(&cfg, "the archers").await;
        let elapsed = start.elapsed();

        assert_eq!(result, None);
        // Deliberately tight: generous over the 300ms PROBE_TIMEOUT but close
        // enough to fail if someone doubles it. A multi-second bound would let
        // the budget drift silently, and bounding this call is the whole point
        // — it sits on the voice path in place of a ~600ms LLM call.
        assert!(
            elapsed < Duration::from_millis(500),
            "expected the probe to return near PROBE_TIMEOUT, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn query_is_url_encoded() {
        let mock = MockServer::start().await;
        // wiremock's `query_param` matcher compares against the *decoded*
        // value, so this only passes if the client actually encodes the
        // space and apostrophe on the wire and the mock server decodes them
        // back to this exact string.
        Mock::given(method("GET"))
            .and(path("/catalog/match"))
            .and(query_param("q", "woman's hour"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({"pid": "b007qlvb", "title": "Woman's Hour", "score": 1.0}),
                ),
            )
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());

        // Assert on the RESULT, not on a request count: `received_requests()`
        // records every request the server sees whether or not a mock matched,
        // so a count of 1 would also hold for a client that mis-encoded the
        // query (or omitted it). Only the mock's own matcher can tell those
        // apart — a mis-encoded query misses it, wiremock answers its default
        // 404, and `catalog_match` returns None, failing this assertion.
        let result = catalog_match(&cfg, "woman's hour").await;
        assert_eq!(
            result,
            Some(CatalogMatch {
                pid: "b007qlvb".to_string(),
                title: "Woman's Hour".to_string(),
                score: 1.0,
            })
        );
    }
}
