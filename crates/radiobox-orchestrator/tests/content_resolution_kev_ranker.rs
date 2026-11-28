//! On-demand ranking with `RADIOBOX_RANKER_BACKEND=kev`, end to end (openspec
//! change `kev-ranker`, tasks 5.3, 5.4 and 5.7).
//!
//! Kev is an in-process stub serving a recorded reply from
//! `crates/radiobox-voice/tests/fixtures/kev-ranker/`; the resolver is a
//! contract-shaped wiremock; Ollama is a stub that counts the Gemma ranking
//! requests it receives, which must be zero on every Kev-backend path (design
//! D6: no fallback to Gemma at run time).
//!
//! Own test binary because the tests install a log-capturing subscriber.

mod kev_common;
mod mcp_contract_common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use kev_common::*;
use mcp_contract_common::{lock_env, multipart_listen_with_source, spawn_server, EnvGuard};
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::ContractExt;
use radiobox_orchestrator::server::ServerState;

// ── 5.3: the ask band and an unreachable Kev, per surface ─────────────────────

/// A mid-band pick on a `/listen` turn asks: a `PickFrom` window opens, the
/// prompt names Kev's choice first, and nothing plays.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/an-unsure-ranker-pick-asks-which-programme-was-meant
#[tokio::test]
async fn a_mid_band_pick_on_a_voice_turn_asks_naming_kevs_choice_first() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;

    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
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
        .expect("an unsure voice turn opens a follow-up window");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    let labels: Vec<&str> = window.candidates.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "More or Less: Behind the Stats",
            "More Than a Game",
            "Moral Maze"
        ],
        "Kev's choice first, then the rest in score order, at most three"
    );
    assert_eq!(
        window.prompt_spoken,
        "I'm not sure. Did you mean More or Less: Behind the Stats, More Than a Game, or Moral Maze?"
    );
    let line = rank_line(&turn.logs, "llm_ranked");
    assert!(line.contains("confirm_trigger=\"unsure\""), "{line}");
    assert!(line.contains("ranker_band=\"ask\""), "{line}");
}

/// The same reply on `/say` cannot open a window: refused, nothing plays.
// spec: content-resolution/an-unsure-ranker-pick-is-refused-where-no-window-can-open
#[tokio::test]
async fn a_mid_band_pick_on_say_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Say,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert_refused(&turn);
    assert!(turn.state.conversation.live_follow_up().await.is_none());
}

/// …nor on the MCP tool surface.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/an-unsure-ranker-pick-is-refused-where-no-window-can-open
#[tokio::test]
async fn a_mid_band_pick_on_the_mcp_surface_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert_eq!(turn.status, StatusCode::NOT_FOUND);
    assert_refused(&turn);
    assert!(turn.state.conversation.live_follow_up().await.is_none());
    // The selection happened and keeps its `rank_path`; the trigger says why
    // it was not played.
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(r#"rank_path="llm_ranked""#)
            && line.contains(r#"confirm_trigger="unsure" ranker="kev""#),
        "{line}"
    );
    assert!(
        !turn.logs.contains("refused as unknown_entity"),
        "{}",
        turn.logs
    );
}

/// …nor on WhatsApp: the turn reacts ❌, plays nothing and opens no window.
// spec: content-resolution/an-unsure-ranker-pick-is-refused-where-no-window-can-open
#[tokio::test]
async fn a_mid_band_pick_on_whatsapp_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let resolver = spawn_resolver(resolver_body(&row, &PLAUSIBLE)).await;
    let (ollama, gemma_calls) = spawn_ollama(no_other_chat).await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let (kev_url, kev_calls, _kev_server) =
        spawn_kev(KevReply::Body(row["response"].clone())).await;
    let reacts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = reacts.clone();
    let bridge = spawn_server(
        Router::new()
            .route(
                "/api/react",
                post(move |Json(body): Json<Value>| {
                    let sink = sink.clone();
                    async move {
                        sink.lock().unwrap().push(body);
                        Json(json!({ "success": true, "message": "ok" }))
                    }
                }),
            )
            .route(
                "/api/send",
                post(|| async { Json(json!({ "success": true, "message": "ok" })) }),
            ),
    )
    .await;

    let mut cfg = base_config(&resolver, &ollama, "play the news").await;
    cfg.subsystems.ranker = kev_config(&kev_url);
    cfg.whatsapp_bridge_url = bridge.base_url.clone();
    cfg.control_group_jid = "allowed@g.us".to_string();
    let state = ServerState::new(cfg).expect("server state");
    let orchestrator = spawn_server(router(state.clone())).await;
    let ack = reqwest::Client::new()
        .post(format!("{}/whatsapp/inbound", orchestrator.base_url))
        .json(&json!({
            "chat_jid": "allowed@g.us",
            "sender_jid": "alice@s.whatsapp.net",
            "message_id": "KEVASK1",
            "text": "play the news",
            "timestamp": "2026-11-28T09:00:00Z",
        }))
        .send()
        .await
        .expect("inbound request");
    assert_eq!(ack.status(), StatusCode::OK);
    // The fan-out is detached from the ack: wait for the reaction.
    for _ in 0..200 {
        if !reacts.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let seen = reacts.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["message_id"], json!("KEVASK1"));
    assert_eq!(seen[0]["emoji"], json!("\u{274c}"), "{seen:?}");
    assert_eq!(kev_calls.load(Ordering::SeqCst), 1);
    assert_eq!(gemma_calls.load(Ordering::SeqCst), 0);
    assert!(played(&resolver).await.is_empty());
    assert!(state.conversation.live_follow_up().await.is_none());
}

/// A sound-alike that Kev picks in the play band is still asked about on a
/// voice turn: a `PickFrom` window opens and nothing plays.
// spec: content-resolution/low-confidence-on-demand-match-is-treated-as-not-found
// spec: content-resolution/a-sound-alike-is-never-played-without-a-spoken-yes
#[tokio::test]
async fn a_phonetic_play_band_pick_on_a_voice_turn_asks_instead_of_playing() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let body = resolver_body(&row, &PLAUSIBLE);
    let mut list = body["candidates"].as_array().cloned().expect("candidates");
    list[0] = list[0].clone().with_field("phonetic", json!(true));
    let body = body.with_field("candidates", json!(list));
    let turn = kev_turn(
        Surface::Listen,
        body,
        KevReply::Body(row["response"].clone()),
    )
    .await;

    assert_no_gemma(&turn);
    assert_eq!(turn.kev_calls, 1);
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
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
        .expect("a sound-alike opens a follow-up window");
    assert_eq!(window.kind, ClarificationKind::PickFrom);
    assert_eq!(
        window.candidates[0].id,
        pid(0),
        "Kev's pick is offered first"
    );
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(r#"rank_path="llm_ranked""#)
            && line.contains(r#"confirm_trigger="phonetic""#)
            && line.contains(r#"ranker_band="play""#),
        "{line}"
    );
}

/// A play-band pick plays on every surface, including the MCP one.
// spec: content-resolution/a-confident-ranker-pick-plays
#[tokio::test]
async fn a_play_band_pick_plays_on_the_mcp_surface() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_no_gemma(&turn);
    assert_eq!(turn.status, StatusCode::OK, "{}", turn.body);
    assert_eq!(
        turn.played,
        vec![pid(0)],
        "Kev chose PM, the first candidate"
    );
}

/// Kev unreachable with a plausible candidate: no opinion, so a voice turn
/// asks, highest score first. No Gemma call stands in for Kev.
// spec: content-resolution/an-unreachable-ranker-with-a-plausible-candidate-asks-instead-of-playing
#[tokio::test]
async fn kev_unreachable_with_a_plausible_candidate_asks_on_a_voice_turn() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;
    assert_no_gemma(&turn);
    assert!(turn.played.is_empty(), "played {:?}", turn.played);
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
        .expect("a no-opinion voice turn opens a follow-up window");
    let ids: Vec<&str> = window.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![pid(0), pid(1), pid(2)], "highest score first");
    let line = rank_line(&turn.logs, "fallback_no_opinion");
    assert!(line.contains("confirm_trigger=\"no_opinion\""), "{line}");
}

/// Kev unreachable with nothing plausible: refused.
#[tokio::test]
async fn kev_unreachable_with_nothing_plausible_is_refused() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = kev_turn(
        Surface::Listen,
        resolver_body(&row, &IMPLAUSIBLE),
        KevReply::Unreachable,
    )
    .await;
    assert_no_gemma(&turn);
    assert_refused(&turn);
    rank_line(&turn.logs, "fallback_low_confidence");
}

/// A malformed reply (Kev names an option that was not offered) is refused as
/// `llm_invalid`. The fixture reply with its `choice` changed in code: no row
/// has this shape.
#[tokio::test]
async fn a_malformed_kev_reply_is_refused_as_llm_invalid() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["choice"] = json!("A Title Nobody Offered");
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;
    assert_no_gemma(&turn);
    assert_refused(&turn);
    rank_line(&turn.logs, "llm_invalid");
}

// ── 5.4: the Kev rank events ──────────────────────────────────────────────────

/// Every `rank_path` value the on-demand path may emit: the set the NAS alert
/// and dashboard are written against. Kev adds none (design D3).
const SHIPPED_RANK_PATHS: [&str; 7] = [
    "deterministic_clear",
    "low_confidence",
    "llm_ranked",
    "llm_none",
    "llm_invalid",
    "fallback_no_opinion",
    "fallback_low_confidence",
];

const SHIPPED_CONFIRM_TRIGGERS: [&str; 4] = ["no_opinion", "phonetic", "unsure", "none"];

/// `field="value"` values on the `on-demand ranked` lines.
fn field_values(logs: &str, field: &str) -> Vec<String> {
    let key = format!("{field}=\"");
    logs.lines()
        .filter(|l| l.contains("on-demand ranked"))
        .filter_map(|l| {
            let start = l.find(&key)? + key.len();
            let end = l[start..].find('"')?;
            Some(l[start..start + end].to_string())
        })
        .collect()
}

/// Kev's top probability in a fixture reply, as the client parses it.
fn top_p(reply: &Value) -> f32 {
    let answer = &reply["answers"]["r"];
    let choice = answer["choice"].as_str().expect("choice");
    answer["probabilities"][choice].as_f64().expect("p") as f32
}

#[track_caller]
fn assert_closed_value_sets(logs: &str) {
    for value in field_values(logs, "rank_path") {
        assert!(
            SHIPPED_RANK_PATHS.contains(&value.as_str()),
            "rank_path {value:?}"
        );
    }
    for value in field_values(logs, "confirm_trigger") {
        assert!(
            SHIPPED_CONFIRM_TRIGGERS.contains(&value.as_str()),
            "confirm_trigger {value:?}"
        );
    }
}

/// A Kev answer, on every band, puts `ranker`, `ranker_choice`, `ranker_p` and
/// `ranker_band` on the rank event, selected or refused; `rank_path` stays in
/// the shipped set.
// spec: content-resolution/the-ranker-s-probability-is-on-every-ranker-log-event
// spec: content-resolution/the-confirmation-trigger-is-logged-as-its-own-attribute-with-a-closed-value-set
// spec: content-resolution/a-confident-ranker-pick-plays
#[tokio::test]
async fn kev_answers_put_the_choice_probability_and_band_on_both_rank_events() {
    let _guard = lock_env();

    // Play band: selected, played.
    let row = fixture(PLAY_BAND);
    let p = top_p(&row["response"]);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id={} chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="none" ranker="kev" ranker_choice=PM ranker_p={p} ranker_band="play" ollama_err=None query=the news"#,
            pid(0)
        )),
        "{line}"
    );
    assert_closed_value_sets(&turn.logs);

    // Ask band: selected (the selection happened), confirmed as unsure.
    let row = fixture(MID_BAND);
    let p = top_p(&row["response"]);
    assert_eq!(p, 0.5515);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(r#"rank_path="llm_ranked""#)
            && line.contains(r#"confirm_trigger="unsure" ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.5515 ranker_band="ask" ollama_err=None"#),
        "{line}"
    );
    assert_closed_value_sets(&turn.logs);

    // `none`: refused, no `confirm_trigger`.
    let row = fixture(NONE_ROW);
    let p = top_p(&row["response"]);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &[0.8, 0.7, 0.6]),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: refused as unknown_entity rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=none ranker_p={p} ranker_band="refuse" ollama_err=None query=the news"#
        )),
        "{line}"
    );
    assert!(!line.contains("confirm_trigger"), "{line}");

    // A title below the ask threshold: refused as `llm_none`, band `refuse`.
    // No fixture row has a title below 0.4, so the mid-band reply's p is
    // changed in code.
    let row = fixture(MID_BAND);
    let mut reply = row["response"].clone();
    reply["answers"]["r"]["probabilities"]["More or Less: Behind the Stats"] = json!(0.35);
    let turn = kev_turn(
        Surface::Mcp,
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(reply),
    )
    .await;
    assert_refused(&turn);
    let line = rank_line(&turn.logs, "refused as unknown_entity");
    assert!(
        line.contains(r#"rank_path="llm_none" below_min_plausible=false ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.35 ranker_band="refuse""#),
        "{line}"
    );
    assert!(!line.contains("confirm_trigger"), "{line}");
}

/// Kev unreachable or malformed: the rank event names the ranker and carries
/// the failure reason, and none of the three answer attributes.
// spec: content-resolution/the-ranker-s-probability-is-on-every-ranker-log-event
#[tokio::test]
async fn kev_failures_carry_no_answer_attributes() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let mut malformed = row["response"].clone();
    malformed["answers"]["r"]["choice"] = json!("A Title Nobody Offered");

    for (scores, reply, rank_path) in [
        (PLAUSIBLE, KevReply::Unreachable, "fallback_no_opinion"),
        (
            IMPLAUSIBLE,
            KevReply::Unreachable,
            "fallback_low_confidence",
        ),
        (PLAUSIBLE, KevReply::Body(malformed), "llm_invalid"),
    ] {
        let turn = kev_turn(Surface::Mcp, resolver_body(&row, &scores), reply).await;
        let line = rank_line(&turn.logs, rank_path);
        assert!(line.contains(r#"ranker="kev""#), "{line}");
        for absent in ["ranker_choice", "ranker_p", "ranker_band"] {
            assert!(!line.contains(absent), "{absent} on a failure: {line}");
        }
        assert!(
            line.contains("ollama_err=Some("),
            "failure reason missing: {line}"
        );
        assert_closed_value_sets(&turn.logs);
    }
}

/// The Gemma backend's rank events are today's, byte for byte: no `ranker`
/// attribute and no answer attributes (the Loki contract is pinned in full by
/// `level4_http_e2e.rs::on_demand_rank_path_log_contract_is_unchanged`).
#[tokio::test]
async fn the_gemma_backend_rank_events_carry_no_ranker_attributes() {
    let _guard = lock_env();
    let row = fixture(PLAY_BAND);
    let turn = turn_with(Surface::Mcp, resolver_body(&row, &PLAUSIBLE), None).await;
    assert_eq!(turn.gemma_calls, 1, "the default backend is Gemma");
    assert_eq!(turn.kev_calls, 0);
    let line = rank_line(&turn.logs, "candidate selected");
    assert!(
        line.contains(&format!(
            r#"on-demand ranked: candidate selected rank_path="llm_ranked" chosen_programme_id={} chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger="none" llm_reason=None ollama_err=None query=the news"#,
            pid(0)
        )),
        "{line}"
    );
    assert!(!line.contains("ranker"), "{line}");
}

// ── 5.7: an answer to the question skips the ranker ───────────────────────────

/// The follow-up decider's prompt, which marks its request among the chats.
const DECIDER_PROMPT_MARKER: &str = "answer:<id>";

/// Answer a `PickFrom` window offering `offered` (id, label) with `answer_id`,
/// on a Kev backend serving `kev`. The re-entry's scoped extraction echoes the
/// answered label back as `play_audio(name)`, as Gemma does.
async fn answer_turn(
    offered: &[(&str, &str)],
    answer_id: &'static str,
    re_search: Value,
    kev: KevReply,
) -> Turn {
    let resolver = spawn_resolver(re_search).await;
    let (ollama, gemma_calls) = spawn_ollama(move |body: &Value| {
        if body.to_string().contains(DECIDER_PROMPT_MARKER) {
            return json!({
                "message": {"role": "assistant", "content": format!("answer:{answer_id}")},
                "done": true
            });
        }
        let utterance = body["messages"]
            .as_array()
            .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string();
        json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{"function": {
                    "name": "play_audio",
                    "arguments": {"name": utterance, "heard_text": utterance}
                }}]
            },
            "done": true
        })
    })
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let (kev_url, kev_calls, _kev_server) = spawn_kev(kev).await;

    let mut cfg = base_config(&resolver, &ollama, "behind the stats").await;
    cfg.subsystems.ranker = kev_config(&kev_url);
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .open_follow_up(
            Clarification {
                skill: "bbc".to_string(),
                kind: ClarificationKind::PickFrom,
                candidates: offered
                    .iter()
                    .map(|(id, label)| Candidate {
                        id: id.to_string(),
                        label: label.to_string(),
                    })
                    .collect(),
                original_query: "more or less".to_string(),
                prompt_spoken: "I'm not sure. Did you mean …?".to_string(),
                rounds_used: 0,
                on_dismiss: None,
            },
            std::time::Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let orchestrator = spawn_server(router(state.clone())).await;
    let (status, body) =
        multipart_listen_with_source(&orchestrator.base_url, b"RIFFfakeWAVE", "follow_up").await;
    Turn {
        status,
        body,
        state,
        played: played(&resolver).await,
        kev_calls: kev_calls.load(Ordering::SeqCst),
        gemma_calls: gemma_calls.load(Ordering::SeqCst),
        logs: String::new(),
        kev_requests: Vec::new(),
    }
}

/// The user answered "More or Less: Behind the Stats". The re-search by that
/// label is not a deterministic clear (several close scores), and Kev would be
/// unsure of it (the mid-band reply), which on a follow-up turn would refuse.
/// The answered candidate is in the re-fetched shortlist by `programme_id`, so
/// it plays and Kev is never asked (design "Decided 2026-11-24" item 2).
// spec: content-resolution/an-answer-to-the-question-plays-the-chosen-candidate-without-asking-the-ranker-again
#[tokio::test]
async fn an_answer_in_the_re_fetched_shortlist_plays_without_asking_kev() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = answer_turn(
        &[
            (&pid(1), "More or Less: Behind the Stats"),
            (&pid(0), "More Than a Game"),
        ],
        "kev00001",
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_eq!(
        turn.kev_calls, 0,
        "the user already chose; Kev must not be asked"
    );
    assert_no_gemma(&turn);
    assert_eq!(turn.played, vec![pid(1)], "{}", turn.body);
    assert_eq!(turn.status, StatusCode::OK);
    assert!(!turn.state.conversation.is_awaiting_follow_up().await);
}

/// Decided for task 5.7: when the answered id is NOT in the re-fetched
/// shortlist, the turn ranks as an ordinary follow-up turn. Here Kev is unsure,
/// and a follow-up turn cannot open a second window, so it refuses.
// spec: content-resolution/an-unsure-ranker-pick-is-refused-where-no-window-can-open
#[tokio::test]
async fn an_answer_missing_from_the_re_fetched_shortlist_is_ranked_and_cannot_ask() {
    let _guard = lock_env();
    let row = fixture(MID_BAND);
    let turn = answer_turn(
        &[
            ("kev09999", "More or Less: Behind the Stats"),
            (&pid(0), "More Than a Game"),
        ],
        "kev09999",
        resolver_body(&row, &PLAUSIBLE),
        KevReply::Body(row["response"].clone()),
    )
    .await;
    assert_eq!(
        turn.kev_calls, 1,
        "an id the resolver no longer returns is ranked"
    );
    assert_no_gemma(&turn);
    assert_refused(&turn);
    assert!(
        turn.state.conversation.live_follow_up().await.is_none(),
        "a follow-up turn never opens a second window"
    );
}
