//! The on-demand ranker outcomes the Gemma-backend tests prove, proved again
//! on the Kev backend (openspec change `kev-ranker`, task 5.6). One Gemma test
//! per outcome stays where it was while the rollback setting exists:
//!
//! | outcome | Gemma test kept |
//! |---|---|
//! | plausible subset ranked, pick plays | `content_resolution_llm_ranked_plausible_subset.rs` |
//! | every no-playable ranking refuses | `content_resolution_low_confidence_not_found.rs` |
//! | ranker unreachable, plausible / nothing plausible / voice turn | `content_resolution_ollama_unreachable.rs` |
//! | the rank-event log contract | `level4_http_e2e.rs::on_demand_rank_path_log_contract_is_unchanged` |
//!
//! Kev is the in-process stub of `kev_common`, serving recorded fixture rows.
//! Own test binary because the tests install a log-capturing subscriber.

mod kev_common;
mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use kev_common::*;
use mcp_contract_common::lock_env;
use radiobox_orchestrator::conversation::ClarificationKind;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};

fn rank_lines(logs: &str) -> Vec<&str> {
    logs.lines()
        .filter(|l| l.contains("on-demand ranked"))
        .collect()
}

/// `body` with its candidates replaced by `f(candidates)`.
fn map_candidates(body: Value, f: impl FnOnce(Vec<Value>) -> Vec<Value>) -> Value {
    let list = body["candidates"].as_array().cloned().unwrap_or_default();
    body.with_field("candidates", json!(f(list)))
}

/// A candidate under `MIN_PLAUSIBLE` (0.4) whose title is in no fixture row.
fn below_floor() -> Value {
    contract("resolve-candidates/basic")["candidates"][0]
        .clone()
        .with_field("programme_id", json!("b006qnx3"))
        .with_field("title", json!("Saturday Kitchen"))
        .with_field("score", json!(0.1))
}

// ── Plausible subset, ranked pick plays ───────────────────────────────────────

/// Gemma twin: `content_resolution_llm_ranked_plausible_subset.rs`. The
/// resolver lists a below-floor candidate first and the plausible ones lowest
/// score first; Kev is sent exactly the recorded request (plausible titles
/// only, highest score first, `none` last), and its pick plays.
// spec: content-resolution/ambiguous-query-is-resolved-by-the-ranker-over-the-merged-list
#[tokio::test]
async fn kev_ranks_only_the_plausible_titles_highest_score_first_and_its_pick_plays_as_llm_ranked()
{
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let body = map_candidates(resolver_body(&row, &PLAUSIBLE), |mut list| {
        list.reverse();
        list.insert(0, below_floor());
        list
    });
    let turn = turn_for(
        Surface::Mcp,
        row["query"].as_str().unwrap(),
        body,
        Some(KevReply::Body(row["response"].clone())),
    )
    .await;

    assert_eq!(turn.gemma_calls, 0, "no Gemma call on the Kev backend");
    assert_eq!(turn.kev_requests.len(), 1, "exactly one ranking request");
    let sent = &turn.kev_requests[0];
    assert_eq!(
        sent,
        row["request_body"].as_str().unwrap(),
        "the plausible titles, highest score first, as recorded"
    );
    assert!(
        !sent.contains("Saturday Kitchen"),
        "below-floor leaked: {sent}"
    );
    assert!(!sent.to_lowercase().contains("phonetic"), "{sent}");
    assert!(!sent.to_lowercase().contains("tier"), "{sent}");

    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(turn.played, vec![pid(0)], "Kev chose PM");
    let line = rank_lines(&turn.logs)
        .into_iter()
        .find(|l| l.contains("candidate selected"))
        .unwrap_or_else(|| panic!("no candidate-selected line in: {}", turn.logs));
    assert!(line.contains(r#"rank_path="llm_ranked""#), "{line}");
    assert!(line.contains("chosen_index=0"), "{line}");
    assert!(
        line.contains(&format!("chosen_programme_id={}", pid(0))),
        "{line}"
    );
    assert!(line.contains(r#"ranker="kev" ranker_choice=PM"#), "{line}");
}

// ── Every no-playable ranking refuses ─────────────────────────────────────────

struct RefusalCase {
    label: &'static str,
    candidates: Value,
    reply: KevReply,
    expect_kev_called: bool,
    rank_path: &'static str,
}

/// Gemma twin: `content_resolution_low_confidence_not_found.rs::
/// every_no_playable_ranking_refuses_as_unknown_entity_plays_nothing_and_logs_its_rank_path`.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/the-ranker-s-probability-is-on-every-ranker-log-event
// spec: content-resolution/the-ranker-finds-no-confident-match
// spec: content-resolution/empty-candidate-list-is-refused-as-low-confidence
#[tokio::test]
async fn every_no_playable_kev_ranking_refuses_as_unknown_entity_plays_nothing_and_logs_its_rank_path(
) {
    let _guard = lock_env();
    let none = fixture(NONE_ROW);
    let mid = fixture(MID_BAND);
    let mut not_offered = mid["response"].clone();
    not_offered["answers"]["r"]["choice"] = json!("A Title Nobody Offered");
    let mut weak_title = mid["response"].clone();
    weak_title["answers"]["r"]["probabilities"]["More or Less: Behind the Stats"] = json!(0.35);
    let mut no_probability = mid["response"].clone();
    no_probability["answers"]["r"]["probabilities"]
        .as_object_mut()
        .expect("probabilities")
        .remove("More or Less: Behind the Stats");

    let cases = [
        RefusalCase {
            label: "empty candidate list",
            candidates: contract("resolve-candidates/basic").with_field("candidates", json!([])),
            reply: KevReply::Body(mid["response"].clone()),
            expect_kev_called: false,
            rank_path: r#"rank_path="low_confidence""#,
        },
        RefusalCase {
            label: "Kev chooses none",
            candidates: resolver_body(&none, &PLAUSIBLE),
            reply: KevReply::Body(none["response"].clone()),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_none""#,
        },
        RefusalCase {
            label: "Kev chooses a title below the ask threshold",
            candidates: resolver_body(&mid, &PLAUSIBLE),
            reply: KevReply::Body(weak_title),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.35 ranker_band="refuse""#,
        },
        RefusalCase {
            label: "Kev names an option that was not offered",
            candidates: resolver_body(&mid, &PLAUSIBLE),
            reply: KevReply::Body(not_offered),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_invalid" below_min_plausible=false ranker="kev" ollama_err=Some("Kev reply invalid: the choice A Title Nobody Offered is not among the options")"#,
        },
        RefusalCase {
            label: "Kev's reply has no probability for its choice",
            candidates: resolver_body(&mid, &PLAUSIBLE),
            reply: KevReply::Body(no_probability),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_invalid" below_min_plausible=false ranker="kev" ollama_err=Some("Kev reply invalid: no numeric probability for the choice More or Less: Behind the Stats")"#,
        },
        RefusalCase {
            label: "Kev replies with something that is not JSON",
            candidates: resolver_body(&mid, &PLAUSIBLE),
            reply: KevReply::Raw("not json at all"),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_invalid" below_min_plausible=false ranker="kev" ollama_err=Some("Kev reply invalid: the body is not JSON"#,
        },
        // Populated, nothing above MIN_PLAUSIBLE: the score alone must not
        // refuse it; it goes to Kev, whose `none` is what refuses.
        RefusalCase {
            label: "populated set below MIN_PLAUSIBLE",
            candidates: resolver_body(&none, &IMPLAUSIBLE),
            reply: KevReply::Body(none["response"].clone()),
            expect_kev_called: true,
            rank_path: r#"rank_path="llm_none" below_min_plausible=true"#,
        },
    ];

    for case in cases {
        let label = case.label;
        let turn = kev_turn(Surface::Mcp, case.candidates, case.reply).await;
        assert_eq!(turn.status, StatusCode::NOT_FOUND, "{label}: {}", turn.body);
        assert_eq!(turn.body["ok"], json!(false), "{label}: {}", turn.body);
        assert_eq!(
            turn.body["error"]["kind"],
            json!("unknown_entity"),
            "{label}: {}",
            turn.body
        );
        assert!(turn.played.is_empty(), "{label}: played {:?}", turn.played);
        assert_eq!(turn.gemma_calls, 0, "{label}: Gemma called");
        assert_eq!(
            turn.kev_calls > 0,
            case.expect_kev_called,
            "{label}: Kev calls = {}",
            turn.kev_calls
        );
        let lines = rank_lines(&turn.logs);
        assert_eq!(lines.len(), 1, "{label}: {}", turn.logs);
        assert!(lines[0].contains(case.rank_path), "{label}: {}", lines[0]);
        assert!(!turn.logs.contains("fallback_deterministic"), "{label}");
        assert!(
            !lines[0].contains("confirm_trigger"),
            "{label}: {}",
            lines[0]
        );
    }
}

// ── Below the plausibility floor ──────────────────────────────────────────────

/// Gemma twin: `content_resolution_rank_below_floor_and_fast_path.rs::
/// below_floor_set_goes_whole_to_the_llm_logs_llm_ranked_below_min_plausible_and_plays_the_pick`.
/// No candidate reaches `MIN_PLAUSIBLE`: the whole set still goes to Kev (the
/// recorded request, every title then `none`), and a play-band pick plays.
// spec: content-resolution/non-empty-set-below-the-plausibility-floor-still-reaches-the-llm
#[tokio::test]
async fn a_below_floor_set_goes_whole_to_kev_and_a_play_band_pick_plays_as_llm_ranked() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let turn = turn_for(
        Surface::Mcp,
        row["query"].as_str().unwrap(),
        resolver_body(&row, &IMPLAUSIBLE),
        Some(KevReply::Body(row["response"].clone())),
    )
    .await;

    assert_eq!(turn.gemma_calls, 0, "no Gemma call on the Kev backend");
    assert_eq!(
        turn.kev_requests,
        vec![row["request_body"].as_str().unwrap().to_string()],
        "the full set reaches Kev, not a refusal before it"
    );
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(turn.played, vec![pid(0)], "Kev chose PM at p 0.855");
    let line = rank_line(&turn.logs, "candidate selected");
    for expected in [
        r#"rank_path="llm_ranked""#,
        "chosen_index=0",
        "below_min_plausible=true",
        r#"ranker_band="play""#,
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

// ── Weak answers on a voice turn: refused, never asked ────────────────────────

#[track_caller]
fn assert_no_window_and_refused(turn: &Turn, no_window: bool) {
    assert!(no_window, "a weak answer opened a window: {}", turn.body);
    assert_ne!(
        turn.body["result"]["kind"],
        json!("pick_from"),
        "{}",
        turn.body
    );
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(
        turn.body["error"]["kind"],
        json!("unknown_entity"),
        "{}",
        turn.body
    );
    assert_eq!(turn.gemma_calls, 0);
    assert_eq!(turn.kev_calls, 1);
}

/// A title below the ask threshold, on a turn that could ask: refused as
/// `llm_none`, band `refuse`, no window, no `confirm_trigger`. No fixture row has
/// a title below 0.4, so the mid-band reply's p is changed in code.
// spec: content-resolution/the-ranker-finds-no-confident-match
// spec: content-resolution/a-weak-ranker-pick-is-refused-without-asking
#[tokio::test]
async fn a_weak_kev_pick_on_a_voice_turn_is_refused_without_asking() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["probabilities"]["More or Less: Behind the Stats"] = json!(0.35);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;

    let no_window = turn.state.conversation.live_follow_up().await.is_none();
    assert_no_window_and_refused(&turn, no_window);
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(r#"rank_path="llm_none""#) && line.contains(r#"ranker_band="refuse""#),
        "{line}"
    );
    assert!(!line.contains("confirm_trigger"), "{line}");
}

/// `none` at a probability below the ask threshold is still a refusal, not a
/// question. The `none` row's p is lowered in code.
// spec: content-resolution/the-ranker-finds-no-confident-match
// spec: content-resolution/a-weak-none-is-still-a-refusal
#[tokio::test]
async fn a_weak_kev_none_on_a_voice_turn_is_a_refusal() {
    let _guard = lock_env();
    let row = fixture(NONE_ROW);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["probabilities"]["none"] = json!(0.3);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;

    let no_window = turn.state.conversation.live_follow_up().await.is_none();
    assert_no_window_and_refused(&turn, no_window);
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(
            r#"rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=none ranker_p=0.3 ranker_band="refuse""#
        ),
        "{line}"
    );
}

// ── Kev unreachable ───────────────────────────────────────────────────────────

/// Gemma twin: `content_resolution_ollama_unreachable.rs::
/// ollama_unreachable_with_a_plausible_candidate_plays_nothing_and_logs_fallback_no_opinion_with_the_reason`.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/an-unreachable-ranker-does-not-fall-back-to-a-deterministic-first-pick
#[tokio::test]
async fn kev_unreachable_with_a_plausible_candidate_plays_nothing_and_logs_fallback_no_opinion_with_the_reason(
) {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;

    // The MCP surface cannot ask: a refusal, never a played best guess.
    assert_eq!(turn.status, StatusCode::NOT_FOUND, "{}", turn.body);
    assert_eq!(turn.body["error"]["kind"], json!("unknown_entity"));
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.gemma_calls, 0, "no Gemma call stands in for Kev");

    let line = rank_line(&turn.logs, "fallback_no_opinion");
    assert!(line.contains("below_min_plausible=false"), "{line}");
    assert!(line.contains(r#"confirm_trigger="no_opinion""#), "{line}");
    assert!(
        line.contains("ollama_err=Some("),
        "failure reason missing: {line}"
    );
    assert!(
        !turn.logs.contains("fallback_deterministic"),
        "{}",
        turn.logs
    );
}

/// Gemma twin: `content_resolution_ollama_unreachable.rs::
/// ollama_unreachable_with_nothing_plausible_refuses_as_unknown_entity_and_logs_fallback_low_confidence_with_the_reason`.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/an-unreachable-ranker-with-nothing-plausible-is-refused
#[tokio::test]
async fn kev_unreachable_with_nothing_plausible_refuses_as_unknown_entity_and_logs_fallback_low_confidence_with_the_reason(
) {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &IMPLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;

    assert_eq!(turn.status, StatusCode::NOT_FOUND, "{}", turn.body);
    assert_eq!(turn.body["ok"], json!(false));
    assert_eq!(turn.body["error"]["kind"], json!("unknown_entity"));
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.gemma_calls, 0);

    let line = rank_line(&turn.logs, "fallback_low_confidence");
    assert!(line.contains("refused as unknown_entity"), "{line}");
    assert!(line.contains("below_min_plausible=true"), "{line}");
    assert!(
        line.contains("ollama_err=Some("),
        "failure reason missing: {line}"
    );
}

/// Gemma twin: `content_resolution_ollama_unreachable.rs::
/// ollama_unreachable_on_a_voice_turn_plays_nothing_and_asks_pick_from_over_the_plausible_candidates_highest_score_first`.
/// The resolver lists the candidates lowest score first, so the offered order
/// can only come from the scores.
// spec: content-resolution/an-unreachable-ranker-does-not-fall-back-to-a-deterministic-first-pick
// spec: content-resolution/an-unreachable-ranker-with-a-plausible-candidate-asks-instead-of-playing
#[tokio::test]
async fn kev_unreachable_on_a_voice_turn_plays_nothing_and_asks_pick_from_over_the_plausible_candidates_highest_score_first(
) {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let body = map_candidates(resolver_body(&row, &PLAUSIBLE), |mut list| {
        list.reverse();
        list
    });
    let turn = kev_turn(Surface::Listen, body, KevReply::Unreachable).await;

    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.gemma_calls, 0);
    let line = rank_line(&turn.logs, "fallback_no_opinion");
    assert!(line.contains(r#"confirm_trigger="no_opinion""#), "{line}");
    assert!(
        line.contains("ollama_err=Some("),
        "failure reason missing: {line}"
    );
    assert!(
        !turn.logs.contains("fallback_deterministic"),
        "{}",
        turn.logs
    );

    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(turn.body["ok"], json!(true), "{}", turn.body);
    assert_eq!(
        turn.body["result"]["kind"],
        json!("pick_from"),
        "{}",
        turn.body
    );
    let (window, _deadline) = turn
        .state
        .conversation
        .live_follow_up()
        .await
        .expect("an ambiguous voice turn opens a follow-up window");
    assert_eq!(window.skill, "bbc");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    let ids: Vec<&str> = window.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![pid(0), pid(1), pid(2)], "highest score first");
    let labels: Vec<&str> = window.candidates.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        titles(&row)[..3].to_vec(),
        "the row's titles, by score"
    );
}

// ── The rank-event log contract on the Kev backend ────────────────────────────

/// Gemma twin: `level4_http_e2e.rs::on_demand_rank_path_log_contract_is_unchanged`.
/// The `rank_path` lines that `content_resolution_kev_ranker.rs` does not pin
/// in full on the Kev backend: the two that never reach the ranker, the
/// phonetic confirm on a ranked pick, `llm_invalid`, and both fallbacks.
/// Message, field names, order and values in one contiguous substring.
// spec: content-resolution/the-ranker-s-probability-is-on-every-ranker-log-event
// spec: content-resolution/deterministic-clear-match-is-selected-without-llm
// spec: content-resolution/empty-candidate-list-is-refused-as-low-confidence
// spec: content-resolution/the-confirmation-trigger-is-logged-as-its-own-attribute-with-a-closed-value-set
// spec: content-resolution/a-sound-alike-is-never-played-without-a-spoken-yes
// spec: content-resolution/the-fast-path-never-opens-a-window
#[tokio::test]
async fn kev_on_demand_rank_path_log_contract() {
    let _guard = lock_env();
    let play = fixture(PLAY_BAND);
    let mid = fixture(MID_BAND);
    let mut not_offered = mid["response"].clone();
    not_offered["answers"]["r"]["choice"] = json!("A Title Nobody Offered");
    let mut logs = String::new();

    // deterministic_clear: one candidate far ahead; Kev is not asked.
    let clear = map_candidates(resolver_body(&play, &[1.0, 0.0, 0.0, 0.0]), |list| list);
    let turn = turn_for(
        Surface::Mcp,
        "kev contract deterministic",
        clear,
        Some(KevReply::Body(play["response"].clone())),
    )
    .await;
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(turn.kev_calls, 0, "a deterministic clear never asks Kev");
    logs.push_str(&turn.logs);

    // low_confidence: an empty list; Kev is not asked.
    let turn = turn_for(
        Surface::Mcp,
        "kev contract empty",
        contract("resolve-candidates/basic").with_field("candidates", json!([])),
        Some(KevReply::Body(play["response"].clone())),
    )
    .await;
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    assert_eq!(turn.kev_calls, 0);
    logs.push_str(&turn.logs);

    // llm_ranked on a phonetic pick: a play-band answer, still confirmed.
    let phonetic = map_candidates(resolver_body(&play, &PLAUSIBLE), |mut list| {
        list[0] = list[0].clone().with_field("phonetic", json!(true));
        list
    });
    let turn = turn_for(
        Surface::Mcp,
        "kev contract phonetic confirm",
        phonetic,
        Some(KevReply::Body(play["response"].clone())),
    )
    .await;
    assert_eq!(
        turn.status,
        StatusCode::NOT_FOUND,
        "a sound-alike must not play unconfirmed, and the MCP surface cannot ask"
    );
    assert!(turn.played.is_empty());
    logs.push_str(&turn.logs);

    // llm_invalid.
    let turn = turn_for(
        Surface::Mcp,
        "kev contract llm invalid",
        resolver_body(&mid, &PLAUSIBLE),
        Some(KevReply::Body(not_offered)),
    )
    .await;
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    logs.push_str(&turn.logs);

    // fallback_no_opinion and fallback_low_confidence.
    let turn = turn_for(
        Surface::Mcp,
        "kev contract fallback no opinion",
        resolver_body(&mid, &PLAUSIBLE),
        Some(KevReply::Unreachable),
    )
    .await;
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    logs.push_str(&turn.logs);
    let turn = turn_for(
        Surface::Mcp,
        "kev contract fallback low confidence",
        resolver_body(&mid, &IMPLAUSIBLE),
        Some(KevReply::Unreachable),
    )
    .await;
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    logs.push_str(&turn.logs);

    assert_logged_once(
        &logs,
        &format!(
            r#"on-demand ranked: deterministic clear rank_path="deterministic_clear" chosen_programme_id={} chosen_title=PM score=1.0 query=kev contract deterministic"#,
            pid(0)
        ),
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: low confidence — empty candidate list rank_path="low_confidence" query=kev contract empty candidate_count=0"#,
    );
    assert_logged_once(
        &logs,
        &format!(
            r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id={} chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="phonetic" ranker="kev" ranker_choice=PM ranker_p=0.8552 ranker_band="play" ollama_err=None query=kev contract phonetic confirm"#,
            pid(0)
        ),
    );
    assert_logged_once(
        &logs,
        r#"on-demand ranked: refused as unknown_entity rank_path="llm_invalid" below_min_plausible=false ranker="kev" ollama_err=Some("Kev reply invalid: the choice A Title Nobody Offered is not among the options") query=kev contract llm invalid"#,
    );
    // The transport error is not reproducible verbatim: pinned up to it.
    assert_logged_once(
        &logs,
        &format!(
            r#"on-demand ranked: candidate selected rank_path="fallback_no_opinion" chosen_programme_id={} chosen_title={} chosen_index=0 below_min_plausible=false confirm_trigger="no_opinion" ranker="kev" ollama_err=Some("#,
            pid(0),
            titles(&mid)[0]
        ),
    );
    assert_logged_once(&logs, "query=kev contract fallback no opinion");
    assert_logged_once(
        &logs,
        r#"on-demand ranked: refused as unknown_entity rank_path="fallback_low_confidence" below_min_plausible=true ranker="kev" ollama_err=Some("#,
    );
    assert_logged_once(&logs, "query=kev contract fallback low confidence");

    for value in field_values(&logs, "rank_path") {
        assert!(
            SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "unexpected rank_path {value:?}"
        );
    }
    for value in field_values(&logs, "confirm_trigger") {
        assert!(
            SHIPPED_CONFIRM_TRIGGERS.contains(&value.as_str()),
            "unexpected confirm_trigger {value:?}"
        );
        assert!(
            !SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "confirm_trigger {value:?} collides with a rank_path value"
        );
    }
}

const SHIPPED_RANK_PATHS: [&str; 7] = [
    "deterministic_clear",
    "low_confidence",
    "llm_ranked",
    "llm_none",
    "llm_invalid",
    "fallback_no_opinion",
    "fallback_low_confidence",
];

/// `unsure` is the Kev ask band's trigger (design D3).
const SHIPPED_CONFIRM_TRIGGERS: [&str; 4] = ["no_opinion", "phonetic", "unsure", "none"];

#[track_caller]
fn assert_logged_once(haystack: &str, expected: &str) {
    let hits = haystack.lines().filter(|l| l.contains(expected)).count();
    assert_eq!(
        hits,
        1,
        "expected exactly one line containing:\n  {expected}\ngot {hits}:\n{}",
        rank_lines(haystack).join("\n")
    );
}

fn field_values(haystack: &str, field: &str) -> Vec<String> {
    let needle = format!("{field}=\"");
    let mut out = Vec::new();
    for line in haystack.lines() {
        let mut rest = line;
        while let Some(at) = rest.find(&needle) {
            rest = &rest[at + needle.len()..];
            out.push(rest.split('"').next().unwrap_or_default().to_string());
        }
    }
    out
}
