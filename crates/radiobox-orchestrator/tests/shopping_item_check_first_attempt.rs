//! shopping-list-write (openspec change `shopping-item-check-ask-again`):
//! a spoken shopping item is checked before it is sent — the first attempt.
//!
//! Each test drives real `/listen` turns (or the skill / MCP / WhatsApp
//! surfaces) against one `ServerState` and asserts on what the WhatsApp
//! bridge stub actually received, what the Piper stub was asked to speak,
//! what the Kev stub was asked, and whether a window opened.

mod http_common;
mod shopping_item_check_common;

use std::sync::atomic::Ordering;

use axum::body::{to_bytes, Body};
use axum::http::Request;
use radiobox_orchestrator::conversation::ClarificationKind;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::skills::shopping_list::ShoppingListSkill;
use radiobox_orchestrator::skills::{OrchestratorContext, WaReplyTarget};
use radiobox_voice::skill::{Claim, Skill};
use radiobox_voice::Utterance;
use serde_json::{json, Value};
use shopping_item_check_common::*;
use tower::util::ServiceExt;

use http_common::{env_guard, spawn_ollama_returning_tool};

/// The turn opened the shopping-item question window.
async fn assert_asked(h: &Harness, body: &Value, item: &str) {
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(body["result"]["expecting_followup"], json!(true), "body: {body}");
    let pending = h.state.conversation.pending().await.expect("a window is open");
    assert_eq!(pending.kind, ClarificationKind::ShoppingItem);
    assert_eq!(pending.skill, "shopping-list");
    assert_eq!(h.sent(), Vec::<String>::new(), "a held item is not sent");
    assert_eq!(h.spoken(), vec![question(item)]);
}

/// No window, no question.
async fn assert_no_window(h: &Harness, body: &Value) {
    assert!(
        body["result"].get("expecting_followup").is_none(),
        "no window: {body}"
    );
    assert!(h.state.conversation.pending().await.is_none());
    assert!(h.state.shopping_item_gate.held().is_none());
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/with-the-check-off-a-spoken-add-is-sent-as-today
#[tokio::test]
async fn with_the_check_off_a_spoken_add_is_sent_as_today_without_kev_or_a_window() {
    let _guard = env_guard();
    let h = harness(Opts {
        check_on: false,
        kev: vec![("chenith", 0.1)],
        script: vec!["add chenith to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_eq!(body["tool"], json!("add_to_shopping_list"), "body: {body}");
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.spoken(), vec!["added chenith"]);
    assert_eq!(h.kev_asked(), Vec::<String>::new(), "Kev is never asked");
    assert_no_window(&h, &body).await;
    assert!(h.saved_known().is_empty());
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-known-item-is-sent-without-asking-kev
#[tokio::test]
async fn a_known_item_is_sent_without_asking_kev() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("butter", 0.1)],
        script: vec!["add butter to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_eq!(h.sent(), vec!["butter"]);
    assert_eq!(h.spoken(), vec!["added butter"]);
    assert_eq!(h.kev_asked(), Vec::<String>::new());
    assert_no_window(&h, &body).await;
}

#[tokio::test]
async fn a_kev_ok_item_is_sent_and_becomes_known() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("halloumi", 0.9)],
        script: vec!["add halloumi to the shopping list.", "add halloumi to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_eq!(h.sent(), vec!["halloumi"]);
    assert_eq!(h.spoken(), vec!["added halloumi"]);
    assert_eq!(h.kev_asked(), vec!["halloumi"]);
    assert_no_window(&h, &body).await;
    assert_eq!(h.saved_known(), vec!["halloumi"]);
    // Known now: the second saying asks no one.
    h.listen("wakeword").await;
    assert_eq!(h.kev_asked(), vec!["halloumi"]);
    assert_eq!(h.sent(), vec!["halloumi", "halloumi"]);
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-kev-held-item-is-asked-about-and-nothing-is-sent
#[tokio::test]
async fn a_kev_held_item_sends_nothing_and_asks() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("chenith", 0.2)],
        script: vec!["add chenith to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_asked(&h, &body, "chenith").await;
    assert_eq!(h.kev_asked(), vec!["chenith"]);
    assert_eq!(body["result"]["item_check"], json!("kev_held"), "body: {body}");
    let held = h.state.shopping_item_gate.held().expect("held");
    assert_eq!(held.item, "chenith");
    assert!(h.saved_known().is_empty());
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-never-item-is-asked-about-and-nothing-is-sent
#[tokio::test]
async fn a_never_item_sends_nothing_and_asks_without_kev() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("that", 0.99)],
        script: vec!["add that to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_asked(&h, &body, "that").await;
    assert_eq!(h.kev_asked(), Vec::<String>::new());
    assert_eq!(body["result"]["item_check"], json!("never"), "body: {body}");
}

/// A hesitation as the item is a never-item on the first attempt: asked
/// about, nothing sent, Kev not asked.
#[tokio::test]
async fn a_hesitation_as_the_item_is_a_never_item() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("um", 0.99)],
        script: vec!["add um to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_asked(&h, &body, "um").await;
    assert_eq!(h.kev_asked(), Vec::<String>::new());
    assert_eq!(body["result"]["item_check"], json!("never"), "body: {body}");
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/kev-unavailable-sends-the-item-as-today
#[tokio::test]
async fn kev_unavailable_sends_the_item_as_today() {
    let _guard = env_guard();
    // The stub answers 500 for an item it has no answer for.
    let h = harness(Opts {
        script: vec!["add chenith to the shopping list."],
        ..Opts::default()
    })
    .await;
    let body = h.listen("wakeword").await;
    assert_eq!(h.kev_asked(), vec!["chenith"]);
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.spoken(), vec!["added chenith"]);
    assert_no_window(&h, &body).await;
    assert!(h.saved_known().is_empty(), "kev_unavailable does not grow the list");
}

/// No Kev backend configured: there is no one to ask, so an unknown item is
/// `kev_unavailable` and sent; the never-list still holds without a model.
#[tokio::test]
async fn without_a_kev_backend_an_unknown_item_is_sent_and_a_never_item_still_asks() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev_backend: false,
        kev: vec![("chenith", 0.1)],
        script: vec!["add chenith to the shopping list.", "add that to the shopping list."],
        ..Opts::default()
    })
    .await;
    h.listen("wakeword").await;
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.kev_asked(), Vec::<String>::new());
    let body = h.listen("wakeword").await;
    assert_eq!(body["result"]["item_check"], json!("never"), "body: {body}");
    assert_eq!(h.sent(), vec!["chenith"]);
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/the-shopping-item-question-may-follow-a-follow-up-turn
/// "put eggs on the…" joined by the continuation window is a FIRST attempt:
/// a held item is asked about, not sent as if it had been said twice.
#[tokio::test]
async fn a_continuation_joined_shopping_add_is_a_first_attempt() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("chenith", 0.2)],
        script: vec!["jarvis, put chenith on the...", "shopping list.", "cheddar."],
        ..Opts::default()
    })
    .await;
    let first = h.listen("wakeword").await;
    assert_eq!(first["result"]["expecting_followup"], json!(true), "body: {first}");
    let joined = h.listen("follow_up").await;
    assert_asked(&h, &joined, "chenith").await;
    // ... and the question's reply is still taken.
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["cheddar"]);
    assert_eq!(h.ollama_calls.load(Ordering::SeqCst), 0);
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-typed-or-direct-tool-add-is-not-checked
#[tokio::test]
async fn a_typed_whatsapp_add_is_not_checked() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("chenith", 0.1)],
        ..Opts::default()
    })
    .await;
    let ctx = OrchestratorContext::with_wa_reply_to(
        h.state.clone(),
        WaReplyTarget {
            chat_jid: "control@g.us".to_string(),
            message_id: "m1".to_string(),
        },
    );
    let routed = h
        .state
        .skill_router
        .route(&ctx, Utterance::text("add chenith to the shopping list"))
        .await;
    let outcome = routed.result.expect("sent");
    assert!(outcome.follow_up.is_none());
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.kev_asked(), Vec::<String>::new());
    assert!(h.state.shopping_item_gate.held().is_none());
}

#[tokio::test]
async fn a_direct_mcp_add_is_not_checked() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("chenith", 0.1)],
        ..Opts::default()
    })
    .await;
    let response = router(h.state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"item": "chenith", "heard_text": "add chenith"}).to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
            .unwrap();
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.kev_asked(), Vec::<String>::new());
}

/// The scoped-LLM path (the picker routed a paraphrase the regex does not
/// catch to the shopping skill) goes through the check too.
#[tokio::test]
async fn the_scoped_llm_path_goes_through_the_check() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "add_to_shopping_list",
        json!({"item": "chenith", "heard_text": "could you put chenith on the list"}),
    )
    .await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let h = harness_with_ollama(
        Opts {
            kev: vec![("chenith", 0.2)],
            ..Opts::default()
        },
        ollama,
        Default::default(),
        previous,
    )
    .await;
    let ctx = OrchestratorContext::new(h.state.clone());
    let outcome = ShoppingListSkill::new()
        .dispatch(
            &ctx,
            &Utterance::text("could you put chenith on the list"),
            Claim::empty(),
        )
        .await
        .expect("dispatch");
    let fu = outcome.follow_up.expect("asks");
    assert_eq!(fu.clarification.kind, ClarificationKind::ShoppingItem);
    assert_eq!(fu.clarification.prompt_spoken, question("chenith"));
    assert!(outcome.confirmation.is_none());
    assert_eq!(h.kev_asked(), vec!["chenith"]);
    assert_eq!(h.sent(), Vec::<String>::new());
}

/// The turn carries the check on its `shopping.item_check` span.
#[tokio::test]
async fn the_turn_logs_item_check_item_p_and_attempt() {
    let _guard = env_guard();
    let h = harness(Opts {
        kev: vec![("chenith", 0.25)],
        script: vec!["add chenith to the shopping list."],
        ..Opts::default()
    })
    .await;
    radiobox_common::span::test_capture_start();
    h.listen("wakeword").await;
    let spans: Vec<Value> = radiobox_common::span::test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|s| s["stage"] == "shopping.item_check")
        .collect();
    assert_eq!(spans.len(), 1, "spans: {spans:?}");
    let attrs = &spans[0]["attrs"];
    assert_eq!(attrs["item_check"], json!("kev_held"));
    assert_eq!(attrs["item_p"], json!(0.25));
    assert_eq!(attrs["item_attempt"], json!(1));
    assert!(attrs.get("item_sent_unconfirmed").is_none());
}
