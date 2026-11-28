//! Tests for `src/kev.rs`: the recorded fixture (tasks 3.1, 3.2) and an
//! in-process axum stub for the failure paths (task 3.3). No network, no
//! running Kev.

use radiobox_voice::kev::{
    build_request, check_reply, parse_reply, KevConfig, KevRanker, KEV_DEFAULT_TIMEOUT,
    KEV_MAX_ATTEMPTS,
};
use radiobox_voice::ranker::RankResult;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

// ── the recorded fixture ─────────────────────────────────────────────────

struct Row {
    name: String,
    query: String,
    candidates: Vec<String>,
    request_body: String,
    response: Value,
}

fn fixture_rows() -> Vec<Row> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kev-ranker");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fixture directory")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("case") && name.ends_with(".json")
        })
        .collect();
    paths.sort();
    let rows: Vec<Row> = paths
        .iter()
        .map(|p| {
            let v: Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
            Row {
                name: p.file_name().unwrap().to_string_lossy().into_owned(),
                query: v["query"].as_str().unwrap().to_string(),
                candidates: v["candidates"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t.as_str().unwrap().to_string())
                    .collect(),
                request_body: v["request_body"].as_str().unwrap().to_string(),
                response: v["response"].clone(),
            }
        })
        .collect();
    assert_eq!(rows.len(), 88, "the fixture holds 22 cases x 4 orders");
    rows
}

fn titles(row: &Row) -> Vec<&str> {
    row.candidates.iter().map(String::as_str).collect()
}

/// Task 3.1: the client's bytes equal the bytes that were posted to Kev, so key
/// order (model/state/questions, type/instructions/criteria, titles in the given
/// order, `none` last) is pinned. A `json!` map would sort the keys.
#[test]
fn request_bytes_equal_the_recorded_request_for_every_fixture_row() {
    for row in fixture_rows() {
        let req = build_request(&row.query, &titles(&row));
        assert_eq!(req.body, row.request_body, "{}", row.name);
    }
}

/// Task 3.2: every recorded reply parses to the recorded choice and its top
/// probability, `probabilities[choice]`.
#[test]
fn every_fixture_reply_parses_to_the_recorded_choice_and_top_probability() {
    for row in fixture_rows() {
        let req = build_request(&row.query, &titles(&row));
        let answer = &row.response["answers"]["r"];
        let choice = answer["choice"].as_str().unwrap();
        let p = answer["probabilities"][choice].as_f64().unwrap() as f32;
        let expected = if choice == "none" {
            RankResult::NoMatch {
                confidence: Some(p),
            }
        } else {
            RankResult::Picked {
                index: row.candidates.iter().position(|t| t == choice).unwrap(),
                reason: None,
                confidence: Some(p),
            }
        };
        let body = serde_json::to_vec(&row.response).unwrap();
        assert_eq!(parse_reply(&req, &body), expected, "{}", row.name);
    }
}

/// Kev's `confidence` field is not p. The fixture shows the two differ on every
/// row, and the client must report p.
#[test]
fn the_reply_confidence_field_is_never_read() {
    let mut differing = 0;
    for row in fixture_rows() {
        let answer = &row.response["answers"]["r"];
        let choice = answer["choice"].as_str().unwrap();
        let p = answer["probabilities"][choice].as_f64().unwrap() as f32;
        let conf = answer["confidence"].as_f64().unwrap() as f32;
        if p != conf {
            differing += 1;
        }
        let req = build_request(&row.query, &titles(&row));
        let got = match parse_reply(&req, &serde_json::to_vec(&row.response).unwrap()) {
            RankResult::Picked { confidence, .. } | RankResult::NoMatch { confidence } => {
                confidence
            }
            RankResult::Invalid => None,
        };
        assert_eq!(got, Some(p), "{}", row.name);
    }
    assert!(differing > 0, "the fixture must show confidence != p");

    // And a reply without a `confidence` field at all still parses.
    let req = build_request("pm", &["PM", "Today"]);
    let body = json!({"answers": {"r": {"type": "choice", "choice": "PM",
        "probabilities": {"PM": 0.45, "Today": 0.3, "none": 0.25}}}});
    assert_eq!(
        parse_reply(&req, body.to_string().as_bytes()),
        RankResult::Picked {
            index: 0,
            reason: None,
            confidence: Some(0.45)
        }
    );
}

// ── de-duplication (no fixture row has duplicate titles) ─────────────────

fn reply(choice: &str, probs: Value) -> Vec<u8> {
    json!({"model": "kev-latest",
           "answers": {"r": {"type": "choice", "choice": choice, "confidence": 0.99,
                             "probabilities": probs}}})
    .to_string()
    .into_bytes()
}

// spec: content-resolution/ambiguous-query-is-resolved-by-the-ranker-over-the-merged-list
#[test]
fn duplicate_titles_keep_the_first_and_map_back_to_the_original_index() {
    let list = ["Today", "More or Less", " more or LESS ", "PM"];
    let req = build_request("more or less", &list);
    // Key order from the bytes, not from a (sorted) parsed map.
    assert!(
        req.body
            .contains("\"criteria\":{\"Today\":null,\"More or Less\":null,\"PM\":null,\"none\":"),
        "{}",
        req.body
    );

    let probs = json!({"Today": 0.1, "More or Less": 0.2, "PM": 0.5, "none": 0.2});
    assert_eq!(
        parse_reply(&req, &reply("PM", probs.clone())),
        RankResult::Picked {
            index: 3,
            reason: None,
            confidence: Some(0.5)
        },
        "PM is index 3 in the ORIGINAL list, 2 among the options sent"
    );
    assert_eq!(
        parse_reply(&req, &reply("More or Less", probs)),
        RankResult::Picked {
            index: 1,
            reason: None,
            confidence: Some(0.2)
        }
    );
}

#[test]
fn a_title_named_none_is_not_sent_as_an_option() {
    let req = build_request("q", &["None", "PM"]);
    assert!(req.body.contains("\"criteria\":{\"PM\":null,\"none\":"));
    // Kev answering "None" (not an option) is invalid, never index 0.
    let probs = json!({"PM": 0.4, "none": 0.6});
    assert_eq!(
        parse_reply(&req, &reply("None", probs)),
        RankResult::Invalid
    );
}

// ── malformed replies ────────────────────────────────────────────────────

#[test]
fn a_choice_that_was_not_offered_is_invalid() {
    let req = build_request("pm", &["PM", "Today"]);
    let probs = json!({"PM": 0.5, "Today": 0.3, "none": 0.2, "Woman's Hour": 0.9});
    assert_eq!(
        parse_reply(&req, &reply("Woman's Hour", probs)),
        RankResult::Invalid
    );
}

#[test]
fn a_missing_probability_is_invalid() {
    let req = build_request("pm", &["PM", "Today"]);
    let probs = json!({"Today": 0.3, "none": 0.2});
    assert_eq!(parse_reply(&req, &reply("PM", probs)), RankResult::Invalid);
    let probs = json!({"PM": "high", "Today": 0.3, "none": 0.2});
    assert_eq!(parse_reply(&req, &reply("PM", probs)), RankResult::Invalid);
}

#[test]
fn an_unparseable_body_is_invalid() {
    let req = build_request("pm", &["PM"]);
    assert_eq!(parse_reply(&req, b"not json"), RankResult::Invalid);
    assert_eq!(parse_reply(&req, b"{\"answers\":{}}"), RankResult::Invalid);
}

/// Every malformed shape says what was wrong, for the rank event's failure
/// reason (content-resolution "The ranker's probability is on every ranker log
/// event").
#[test]
fn a_malformed_reply_names_what_was_wrong() {
    let req = build_request("pm", &["PM", "Today"]);
    let reason = |body: &[u8]| check_reply(&req, body).expect_err("malformed");
    assert!(
        reason(b"not json").starts_with("Kev reply invalid: the body is not JSON"),
        "{}",
        reason(b"not json")
    );
    assert_eq!(
        reason(b"{\"answers\":{}}"),
        "Kev reply invalid: no answers.r.choice"
    );
    assert_eq!(
        reason(&reply(
            "Woman's Hour",
            json!({"PM": 0.5, "none": 0.2, "Woman's Hour": 0.9})
        )),
        "Kev reply invalid: the choice Woman's Hour is not among the options"
    );
    assert_eq!(
        reason(&reply("PM", json!({"Today": 0.3, "none": 0.2}))),
        "Kev reply invalid: no numeric probability for the choice PM"
    );
    // A well-formed reply checks out as what `parse_reply` returns.
    let ok = reply("PM", json!({"PM": 0.7, "Today": 0.2, "none": 0.1}));
    assert_eq!(check_reply(&req, &ok), Ok(parse_reply(&req, &ok)));
}

// ── task 3.3: the HTTP client against an in-process stub ─────────────────

/// A `/v1/systemone` stub: answers `fail_first` requests with 503, then
/// `reply` with 200. Counts requests.
async fn spawn_stub(fail_first: usize, reply: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::{routing::post, Router};

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/systemone",
            post(move || {
                let reply = reply.clone();
                let calls = calls_in.clone();
                async move {
                    if calls.fetch_add(1, Ordering::SeqCst) < fail_first {
                        (StatusCode::SERVICE_UNAVAILABLE, "the server is stopping").into_response()
                    } else {
                        (
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            reply,
                        )
                            .into_response()
                    }
                }
            }),
        );
        axum::serve(listener, app).await.ok();
    });
    (format!("http://{addr}"), calls)
}

fn ranker(base: &str) -> KevRanker {
    KevRanker::new(&KevConfig {
        base_url: base.to_string(),
        timeout: KEV_DEFAULT_TIMEOUT,
    })
    .unwrap()
}

#[tokio::test]
async fn a_malformed_reply_over_http_is_invalid_not_retried() {
    let (base, calls) = spawn_stub(0, b"not json".to_vec()).await;
    let got = ranker(&base).rank("pm", &["PM"]).await.unwrap();
    assert_eq!(got, RankResult::Invalid);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (got, reason) = ranker(&base).rank_explained("pm", &["PM"]).await.unwrap();
    assert_eq!(got, RankResult::Invalid);
    assert!(
        reason.as_deref().is_some_and(|r| r.contains("not JSON")),
        "{reason:?}"
    );
}

#[tokio::test]
async fn a_503_then_success_is_retried_once_and_succeeds() {
    let body = reply("PM", json!({"PM": 0.7, "Today": 0.2, "none": 0.1}));
    let (base, calls) = spawn_stub(1, body).await;
    let got = ranker(&base).rank("pm", &["PM", "Today"]).await.unwrap();
    assert_eq!(
        got,
        RankResult::Picked {
            index: 0,
            reason: None,
            confidence: Some(0.7)
        }
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

// spec: content-resolution/an-unreachable-ranker-does-not-fall-back-to-a-deterministic-first-pick
#[tokio::test]
async fn a_503_on_every_attempt_is_err_after_two_attempts() {
    let body = reply("PM", json!({"PM": 0.7, "none": 0.3}));
    let (base, calls) = spawn_stub(usize::MAX, body).await;
    assert!(ranker(&base).rank("pm", &["PM"]).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), KEV_MAX_ATTEMPTS as usize);
}

/// A stub that accepts the request and never answers. Runs under paused tokio
/// time, so the two 1 s timeouts and the 250 ms pause cost no wall clock.
// spec: content-resolution/an-unreachable-ranker-does-not-fall-back-to-a-deterministic-first-pick
#[tokio::test(start_paused = true)]
async fn a_stub_that_never_answers_is_err_after_two_attempts() {
    use axum::{routing::post, Router};

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/systemone",
            post(move || {
                let calls = calls_in.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    std::future::pending::<String>().await
                }
            }),
        );
        axum::serve(listener, app).await.ok();
    });

    let started = tokio::time::Instant::now();
    let got = ranker(&format!("http://{addr}")).rank("pm", &["PM"]).await;
    assert!(got.is_err(), "{got:?}");
    // The attempt count is read from virtual time, not from `calls`: with the
    // clock paused, tokio may advance to the timeout while a loopback connect is
    // still in flight, so how many requests reach the handler is not
    // deterministic. Two full timeouts plus the pause is exactly two attempts;
    // one attempt would be 1 s, three would be at least 3.25 s.
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2250) && elapsed < Duration::from_millis(3250),
        "{elapsed:?}"
    );
    assert!(calls.load(Ordering::SeqCst) <= 2);
}

#[tokio::test]
async fn an_empty_title_list_is_no_match_with_no_request() {
    let (base, calls) = spawn_stub(0, b"{}".to_vec()).await;
    let got = ranker(&base).rank("pm", &[]).await.unwrap();
    assert_eq!(got, RankResult::NoMatch { confidence: None });
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
