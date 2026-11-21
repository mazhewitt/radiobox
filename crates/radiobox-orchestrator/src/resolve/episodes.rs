use std::time::Duration;

use serde::Deserialize;

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// Budget for ONE attempt at the listing call; a timeout is retried once (see
/// [`programme_episodes_with_limit`]), so the worst case is two budgets. The
/// heard-aware branch fails open, so a slow feed must never hold up the
/// "play X" turn (design: the listing sits on the fast path and the worst case
/// must be today's behaviour).
///
/// 4 s, not 2: on the Pi a COLD listing (the resolver re-parsing the 2.7 MB
/// More or Less feed after its cache expired) measured 2.2–2.8 s on
/// 2026-09-13, so with a 2 s budget every turn after a minute's silence fell
/// open — heard-aware play, stepping and the list all silently degraded in
/// production while the faster dev VM hid it. Warm calls are ~3 ms.
const EPISODES_TIMEOUT: Duration = Duration::from_secs(4);

/// Budget for a `limit`-raised listing. The topic search asks for the whole
/// feed: ~900 KB and 1.05 s cold inside the VM on 2026-09-13 (task 2.4), which
/// leaves almost nothing under the 2 s default, so the raised-cap call gets its
/// own slightly larger budget (the same +2 s over the default it always had,
/// on top of the Pi-measured cold cost above). It still fails open, so the
/// worst case is the no-selector play.
const EPISODES_LIMIT_TIMEOUT: Duration = Duration::from_secs(6);

/// One episode of a programme as listed by the resolver, with the resolver's
/// episode-memory flags joined in.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Episode {
    pub episode_pid: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    /// The feed item's description with markup stripped (`bbc-episode-topic-
    /// and-list`); `None` when the feed has none or the resolver predates it.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub duration_s: Option<f64>,
    #[serde(default)]
    pub heard: bool,
    #[serde(default)]
    pub resume_from_s: Option<f64>,
    /// When this episode was last started, RFC 3339 from the resolver's
    /// episode memory; `None` when never played. Optional on the wire: a
    /// resolver older than `bbc-episode-stepping` omits the field entirely.
    #[serde(default)]
    pub last_played_at: Option<String>,
}

/// `GET /programmes/:programme_id/episodes` response body.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EpisodeListing {
    pub programme_id: String,
    pub episodes: Vec<Episode>,
}

/// GET `{resolver}/programmes/{programme_id}/episodes[?edition_of=<pid>]`
///
/// Newest-first, at most 50, each entry carrying the resolver's `heard` /
/// `resume_from_s` memory flags. `edition_of` restricts the list to episodes of
/// the same edition as that anchor pid.
pub async fn programme_episodes(
    cfg: &Config,
    programme_id: &str,
    edition_of: Option<&str>,
) -> Result<EpisodeListing, ResolverError> {
    programme_episodes_with_limit(cfg, programme_id, edition_of, None).await
}

/// As [`programme_episodes`], with the resolver's default cap of 50 replaced by
/// `limit` when given (1..2000, `bbc-episode-topic-and-list` D15: a topic
/// search spans the whole feed). `None` sends no `limit` at all, so a resolver
/// that predates the parameter sees a byte-identical request.
pub async fn programme_episodes_with_limit(
    cfg: &Config,
    programme_id: &str,
    edition_of: Option<&str>,
    limit: Option<u32>,
) -> Result<EpisodeListing, ResolverError> {
    if cfg.dry_run {
        return Ok(EpisodeListing {
            programme_id: programme_id.to_string(),
            episodes: Vec::new(),
        });
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!(
        "{}/programmes/{}/episodes",
        resolver_base(cfg),
        programme_id
    );

    let timeout = match limit {
        Some(_) => EPISODES_LIMIT_TIMEOUT,
        None => EPISODES_TIMEOUT,
    };
    let mut request = resolver_request(&client, reqwest::Method::GET, &url).timeout(timeout);
    if let Some(pid) = edition_of {
        request = request.query(&[("edition_of", pid)]);
    }
    if let Some(limit) = limit {
        request = request.query(&[("limit", limit.to_string())]);
    }

    // One retry, and only after a TIMEOUT. The resolver keeps parsing the feed
    // after we hang up (its in-flight fetch is shared per programme), so the
    // second call joins that parse and returns as soon as it lands: on the Pi
    // on 2026-09-13 a cold More or Less listing overran the 4 s budget, the
    // retry answered in 0.6 s. Without it "the next one I haven't heard" fell
    // open to a plain "play More or Less" and asked about the heard latest.
    // A refused connection is not retried — a dead resolver fails fast.
    let first = request.try_clone().expect("GET has no body").send().await;
    let resp = match first {
        Ok(resp) => resp,
        Err(e) if e.is_timeout() => {
            tracing::warn!(
                programme_id,
                timeout_ms = timeout.as_millis() as u64,
                episode.listing_retry = true,
                "episode listing timed out; retrying once to join the resolver's in-flight parse"
            );
            request
                .send()
                .await
                .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?
        }
        Err(e) => return Err(ResolverError::ResolverUnreachable(e.to_string())),
    };

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }

    serde_json::from_str(&body).map_err(|e| {
        ResolverError::UpstreamBad(format!("failed to parse episode listing response: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::testutil::test_config;
    use super::*;

    #[tokio::test]
    async fn listing_deserialises_all_fields_and_absent_optionals() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .and(query_param_is_missing("edition_of"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programme_id": "b006qshd",
                "episodes": [
                    {
                        "episode_pid": "m0016abc",
                        "title": "Is every card shuffle unique?",
                        "subtitle": "Tim Harford investigates",
                        "published_at": "2026-09-10T16:30:00Z",
                        "duration_s": 1680.0,
                        "heard": true,
                        "resume_from_s": 840.0,
                        "last_played_at": "2026-09-10T18:00:00.000Z"
                    },
                    {
                        "episode_pid": "m0016def",
                        "title": "Bare minimum"
                    }
                ]
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let listing = programme_episodes(&cfg, "b006qshd", None)
            .await
            .expect("listing should succeed");

        assert_eq!(
            listing,
            EpisodeListing {
                programme_id: "b006qshd".to_string(),
                episodes: vec![
                    Episode {
                        episode_pid: "m0016abc".to_string(),
                        title: "Is every card shuffle unique?".to_string(),
                        subtitle: Some("Tim Harford investigates".to_string()),
                        description: None,
                        published_at: Some("2026-09-10T16:30:00Z".to_string()),
                        duration_s: Some(1680.0),
                        heard: true,
                        resume_from_s: Some(840.0),
                        last_played_at: Some("2026-09-10T18:00:00.000Z".to_string()),
                    },
                    // Absent optionals default rather than failing the parse.
                    Episode {
                        episode_pid: "m0016def".to_string(),
                        title: "Bare minimum".to_string(),
                        subtitle: None,
                        description: None,
                        published_at: None,
                        duration_s: None,
                        heard: false,
                        resume_from_s: None,
                        last_played_at: None,
                    },
                ],
            }
        );
    }

    #[tokio::test]
    async fn edition_of_is_sent_as_a_query_param_when_some() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .and(query_param("edition_of", "m0016abc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programme_id": "b006qshd",
                "episodes": []
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let listing = programme_episodes(&cfg, "b006qshd", Some("m0016abc"))
            .await
            .expect("listing with edition_of should succeed");

        assert_eq!(listing.programme_id, "b006qshd");
        assert!(listing.episodes.is_empty());
    }

    #[tokio::test]
    async fn unknown_programme_maps_to_unknown_entity() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b0000000/episodes"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": { "kind": "unknown_entity", "message": "no RSS feed for b0000000" }
            })))
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let err = programme_episodes(&cfg, "b0000000", None)
            .await
            .expect_err("404 unknown_entity should be an error");

        match err {
            ResolverError::UnknownEntity(msg) => assert_eq!(msg, "no RSS feed for b0000000"),
            other => panic!("expected UnknownEntity, got {other:?}"),
        }
    }

    /// A resolver that never answers in budget: the first attempt times out,
    /// the one retry times out too, and the caller gets `ResolverUnreachable`
    /// after two budgets — never the client's 30 s default.
    #[tokio::test]
    async fn slow_resolver_maps_to_unreachable_after_one_retry() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(12))
                    .set_body_json(json!({ "programme_id": "b006qshd", "episodes": [] })),
            )
            .expect(2)
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let started = std::time::Instant::now();
        let err = programme_episodes(&cfg, "b006qshd", None)
            .await
            .expect_err("a 12s response must not be awaited");

        assert!(
            matches!(err, ResolverError::ResolverUnreachable(_)),
            "expected ResolverUnreachable, got {err:?}"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(8) && elapsed < Duration::from_secs(10),
            "gave up after {elapsed:?}, expected two 4s budgets"
        );
    }

    /// The Pi on 2026-09-13: a cold parse overran the 4 s budget, but the
    /// resolver kept parsing after the hang-up, so a second call joined the
    /// in-flight fetch and answered in 0.6 s. The listing must retry once on a
    /// timeout rather than fall open to the no-selector play.
    // spec: episode-navigation/a-listing-that-times-out-once-is-retried-not-abandoned
    #[tokio::test]
    async fn a_listing_that_times_out_once_is_retried_and_succeeds() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(12))
                    .set_body_json(json!({ "programme_id": "b006qshd", "episodes": [] })),
            )
            .up_to_n_times(1)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(600))
                    .set_body_json(json!({ "programme_id": "b006qshd", "episodes": [] })),
            )
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let started = std::time::Instant::now();
        let listing = programme_episodes(&cfg, "b006qshd", None)
            .await
            .expect("the retry joins the warm parse");
        assert_eq!(listing.programme_id, "b006qshd");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(4) && elapsed < Duration::from_secs(6),
            "took {elapsed:?}, expected one 4s budget plus the 0.6s retry"
        );
    }

    /// The Pi's cold listing (2.2–2.8 s measured 2026-09-13) must fit the
    /// budget: a 2.5 s reply is a success, not "unreachable".
    #[tokio::test]
    async fn a_pi_cold_listing_of_two_and_a_half_seconds_is_awaited() {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/programmes/b006qshd/episodes"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(2500))
                    .set_body_json(json!({ "programme_id": "b006qshd", "episodes": [] })),
            )
            .mount(&mock)
            .await;

        let cfg = test_config(mock.uri());
        let listing = programme_episodes(&cfg, "b006qshd", None)
            .await
            .expect("a 2.5 s listing is within budget");
        assert_eq!(listing.programme_id, "b006qshd");
    }

    // spec: episode-navigation/a-listing-that-times-out-once-is-retried-not-abandoned
    #[tokio::test]
    async fn connection_refused_maps_to_unreachable() {
        // Port 9 (discard) with nothing listening on loopback.
        let cfg = test_config("http://127.0.0.1:9".to_string());
        let started = std::time::Instant::now();
        let err = programme_episodes(&cfg, "b006qshd", None)
            .await
            .expect_err("connection refused should be an error");

        assert!(
            matches!(err, ResolverError::ResolverUnreachable(_)),
            "expected ResolverUnreachable, got {err:?}"
        );
        // A refused connection is not a timeout: no retry, fail fast.
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "took {:?}, a dead resolver must not be retried",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn dry_run_returns_an_empty_listing() {
        let mut cfg = test_config("http://127.0.0.1:9".to_string());
        cfg.dry_run = true;

        let listing = programme_episodes(&cfg, "b006qshd", None).await.unwrap();

        assert_eq!(listing.programme_id, "b006qshd");
        assert!(listing.episodes.is_empty());
    }
}
