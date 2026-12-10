//! shopping-list-write + continued-conversation (openspec change
//! `shopping-item-check-ask-again`): the reply to "I heard '<item>'. What
//! should I add?" and what happens when nobody answers.
//!
//! The reply goes through the real `/listen` follow-up executor. The Ollama
//! stub counts every chat call: no reply may reach the follow-up decider, the
//! picker or any LLM, so the count stays 0.
//!
//! Timing: a test whose reply must land inside the window gets a window of a
//! minute (`LONG`), so nothing races the deadline, and asserts on state. A
//! test about the no-answer send gets a short window and POLLS for the send
//! (or for the send having run). The deadline edge cases themselves are
//! gate-level tests under paused time (`skills/shopping_item_gate_tests.rs`).

mod http_common;
mod shopping_item_check_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use radiobox_orchestrator::conversation::ClarificationKind;
use serde_json::{json, Value};
use shopping_item_check_common::*;

use http_common::{env_guard, BridgeMode};

const ASK: &str = "add chenith to the shopping list.";

fn no_llm(h: &Harness) {
    assert_eq!(
        h.ollama_calls.load(Ordering::SeqCst),
        0,
        "the reply must not reach the follow-up decider, the picker or any LLM"
    );
}

/// The reply was taken: window closed, nothing held, no "<item>?" to come.
async fn taken(h: &Harness) {
    assert!(h.state.conversation.pending().await.is_none());
    assert!(h.state.shopping_item_gate.held().is_none());
}

fn long(script: Vec<&'static str>, kev: Vec<(&'static str, f64)>) -> Opts {
    Opts {
        kev,
        script,
        window: LONG,
        grace: LONG,
        ..Opts::default()
    }
}

fn short(script: Vec<&'static str>, kev: Vec<(&'static str, f64)>) -> Opts {
    Opts {
        kev,
        script,
        window: SHORT,
        grace: Duration::from_millis(100),
        ..Opts::default()
    }
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-reply-to-the-shopping-item-question-bypasses-the-decider
// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-reply-to-the-shopping-item-question-bypasses-the-layered-order
#[tokio::test]
async fn a_bare_reply_is_framed_as_an_add_and_sent_without_the_decider() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "Halloumi."], vec![("chenith", 0.2), ("halloumi", 0.3)])).await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert_eq!(body["tool"], json!("add_to_shopping_list"), "body: {body}");
    assert_eq!(h.sent(), vec!["halloumi"]);
    assert_eq!(h.spoken(), vec![question("chenith"), "added halloumi".to_string()]);
    no_llm(&h);
    // Second attempt: Kev held it again, it is sent anyway and becomes known.
    assert_eq!(h.kev_asked(), vec!["chenith", "halloumi"]);
    assert_eq!(h.saved_known(), vec!["halloumi"]);
    taken(&h).await;
}

#[tokio::test]
async fn a_full_sentence_reply_is_used_as_it_is() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "put cheddar on the shopping list."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    // Framed again it would be "put cheddar on the shopping list" (a
    // never-item: it holds "shopping list").
    assert_eq!(h.sent(), vec!["cheddar"]);
    assert_eq!(h.spoken().last().map(String::as_str), Some("added cheddar"));
    no_llm(&h);
    taken(&h).await;
}

/// While the window is open the satellite runs no wake-word detection: the
/// speaker saying it again, wake phrase and all, arrives as `follow_up`. It
/// is the item's second attempt, so a Kev-held item is sent.
// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/said-again-with-the-wake-phrase-inside-the-window-is-the-answer
#[tokio::test]
async fn said_again_with_the_wake_phrase_inside_the_window_is_the_second_attempt() {
    let _guard = env_guard();
    let h = harness(long(
        vec![ASK, "hey jarvis, add blorp to the shopping list."],
        vec![("chenith", 0.2), ("blorp", 0.1)],
    ))
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert!(body["result"].get("expecting_followup").is_none(), "never asks twice: {body}");
    assert_eq!(h.sent(), vec!["blorp"]);
    assert_eq!(h.saved_known(), vec!["blorp"]);
    no_llm(&h);
    taken(&h).await;
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/stop-and-dismissal-still-close-the-shopping-item-question
#[tokio::test]
async fn never_mind_stop_and_nothing_close_the_window_and_drop_the_item() {
    for reply in ["never mind.", "stop.", "nothing."] {
        let _guard = env_guard();
        let h = harness(long(vec![ASK, reply], vec![("chenith", 0.2)])).await;
        h.listen("wakeword").await;
        let body = h.listen("follow_up").await;
        assert!(body["result"].get("expecting_followup").is_none(), "{reply}: {body}");
        // Dropped, so nothing can be sent later either.
        taken(&h).await;
        assert_eq!(h.sent(), Vec::<String>::new(), "{reply}");
        no_llm(&h);
    }
}

/// "thank you" in the window closes it but is no answer and no cancel: a
/// Kev-held item still ends as "<item>?".
// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-courtesy-reply-closes-the-shopping-item-question-without-cancelling-it
#[tokio::test]
async fn a_courtesy_reply_closes_the_window_but_the_item_still_goes_out_with_a_question_mark() {
    let _guard = env_guard();
    // The reply is sent at once; the window (3 s) is far from racing it.
    let h = harness(Opts {
        window: Duration::from_secs(3),
        grace: Duration::from_millis(100),
        ..long(vec![ASK, "thank you."], vec![("chenith", 0.2)])
    })
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert!(body["result"].get("expecting_followup").is_none(), "closed: {body}");
    assert!(h.state.conversation.pending().await.is_none());
    assert!(h.state.shopping_item_gate.held().is_some(), "not cancelled");
    assert_eq!(h.wait_for_sends(1, POLL).await, vec!["chenith?"]);
    no_llm(&h);
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-never-item-said-twice-is-not-sent-and-the-box-says-so
#[tokio::test]
async fn a_never_item_said_twice_is_not_sent_and_the_box_says_so() {
    let _guard = env_guard();
    let h = harness(long(vec!["add that to the shopping list.", "that."], vec![])).await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(h.sent(), Vec::<String>::new());
    assert_eq!(h.spoken(), vec![question("that"), SORRY.to_string()]);
    assert!(h.saved_known().is_empty());
    assert!(body["result"].get("expecting_followup").is_none(), "never asks twice");
    no_llm(&h);
    taken(&h).await;
}

/// A reply with no sendable item ("x": one character) is a never-item on the
/// second attempt: nothing sent, the sorry line, and the held item is taken.
#[tokio::test]
async fn an_unsendable_answer_is_a_never_item() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "x."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(h.sent(), Vec::<String>::new());
    assert_eq!(h.spoken(), vec![question("chenith"), SORRY.to_string()]);
    no_llm(&h);
    taken(&h).await;
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/an-item-said-a-second-time-is-sent
#[tokio::test]
async fn a_kev_held_item_said_twice_is_sent_and_becomes_known() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "chenith."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    assert!(body["result"].get("expecting_followup").is_none(), "never asks twice");
    assert_eq!(h.sent(), vec!["chenith"]);
    assert_eq!(h.spoken(), vec![question("chenith"), "added chenith".to_string()]);
    assert_eq!(h.saved_known(), vec!["chenith"]);
    no_llm(&h);
    taken(&h).await;
}

/// Silence (or punctuation only) is not an answer: never the item "", and
/// the window keeps listening.
#[tokio::test]
async fn a_punctuation_only_reply_leaves_the_window_listening() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "..."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    h.still_listening(&body).await;
    assert_eq!(h.sent(), Vec::<String>::new());
    no_llm(&h);
}

/// The live case (Pi, 2026-12-09, `.scratch/shopping-list-mishearing/02`):
/// the follow-up capture was "um..." and it was sent as the item "um..".
/// A hesitation is not an answer: the window keeps listening, the item stays
/// held, nothing is sent or spoken; the real reply after it is the answer.
// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-hesitation-is-not-an-answer
#[tokio::test]
async fn a_hesitation_reply_keeps_listening_and_the_next_reply_is_the_answer() {
    let _guard = env_guard();
    let h = harness(long(
        vec!["add plasters to the shopping list.", "um...", "plasters."],
        vec![("plasters", 0.487), ("um..", 0.24), ("um", 0.24)],
    ))
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    h.still_listening(&body).await;
    assert_eq!(h.state.shopping_item_gate.held().unwrap().item, "plasters");
    assert_eq!(h.sent(), Vec::<String>::new());
    assert_eq!(h.spoken(), vec![question("plasters")], "nothing spoken for the hesitation");
    assert_eq!(h.kev_asked(), vec!["plasters"]);
    no_llm(&h);
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["plasters"]);
    assert_eq!(h.saved_known(), vec!["plasters"]);
    no_llm(&h);
    taken(&h).await;
}

/// "you." is what the recogniser writes for silence; "um um." is a repeated
/// hesitation. Neither is an answer.
#[tokio::test]
async fn a_bare_you_or_a_repeated_hesitation_keeps_listening() {
    for reply in ["you.", "um um.", "uh, um", "okay.", "yes."] {
        let _guard = env_guard();
        let h = harness(long(vec![ASK, reply], vec![("chenith", 0.2)])).await;
        h.listen("wakeword").await;
        let body = h.listen("follow_up").await;
        h.still_listening(&body).await;
        assert_eq!(h.sent(), Vec::<String>::new(), "{reply}");
        assert_eq!(h.spoken(), vec![question("chenith")], "{reply}");
        no_llm(&h);
    }
}

/// A Kev-held item still ends as "<item>?" when only a hesitation came.
#[tokio::test]
async fn after_only_a_hesitation_a_kev_held_item_still_goes_out_with_a_question_mark() {
    let _guard = env_guard();
    let h = harness(short(vec![ASK, "um..."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.wait_for_sends(1, POLL).await, vec!["chenith?"]);
    no_llm(&h);
}

/// A leading hesitation is dropped from a real reply.
#[tokio::test]
async fn a_leading_hesitation_is_dropped_from_the_reply() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "um, plasters."], vec![("chenith", 0.2), ("plasters", 0.4)])).await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["plasters"]);
    no_llm(&h);
    taken(&h).await;
}

/// Belt and braces: a full sentence adding a hesitation, said as the answer,
/// is a never-item: nothing sent, the sorry line, Kev not asked.
#[tokio::test]
async fn a_hesitation_said_as_a_full_add_on_the_second_attempt_is_not_sent() {
    let _guard = env_guard();
    let h = harness(long(
        vec![ASK, "add um to the shopping list."],
        vec![("chenith", 0.2), ("um", 0.9)],
    ))
    .await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), Vec::<String>::new());
    assert_eq!(h.spoken(), vec![question("chenith"), SORRY.to_string()]);
    assert_eq!(h.kev_asked(), vec!["chenith"]);
    no_llm(&h);
    taken(&h).await;
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-command-spoken-into-the-shopping-item-question-runs-as-a-command
#[tokio::test]
async fn a_command_in_the_window_runs_and_the_held_item_still_goes_out_once() {
    let _guard = env_guard();
    let h = harness(Opts {
        window: Duration::from_secs(3),
        grace: Duration::from_millis(100),
        ..long(vec![ASK, "play radio 4."], vec![("chenith", 0.2)])
    })
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    // The BBC live-station claim took it (the resolver stub is absent, so
    // the play itself fails) — it was NOT made the item "play radio 4".
    let tool = body["tool"].as_str().unwrap_or_default();
    assert_eq!(tool, "play_live_radio", "body: {body}");
    assert_eq!(h.sent(), Vec::<String>::new());
    assert!(h.state.conversation.pending().await.is_none(), "window closed");
    assert!(h.state.shopping_item_gate.held().is_some(), "not the answer");
    no_llm(&h);
    assert_eq!(h.wait_for_sends(1, POLL).await, vec!["chenith?"]);
    assert!(h.state.shopping_item_gate.held().is_none(), "sent once: nothing left");
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-long-capture-in-the-shopping-item-question-is-not-an-answer
#[tokio::test]
async fn a_nine_word_capture_is_not_an_answer_and_the_window_keeps_listening() {
    let _guard = env_guard();
    let h = harness(long(
        vec![ASK, "and now the news at six o'clock with sarah."],
        vec![("chenith", 0.2)],
    ))
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    h.still_listening(&body).await;
    assert_eq!(h.sent(), Vec::<String>::new());
    no_llm(&h);
}

#[tokio::test]
async fn a_six_word_item_is_accepted() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "two tins of chopped plum tomatoes."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["two tins of chopped plum tomatoes"]);
    no_llm(&h);
    taken(&h).await;
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/nobody-answers-a-kev-held-item-is-sent-with-a-question-mark
#[tokio::test]
async fn nobody_answers_a_kev_held_item_is_sent_once_with_a_question_mark() {
    let _guard = env_guard();
    let h = harness(short(vec![ASK], vec![("chenith", 0.2)])).await;
    radiobox_common::span::test_capture_start();
    h.listen("wakeword").await;
    h.wait_for_no_answer_runs(1, POLL).await;
    assert_eq!(h.sent(), vec!["chenith?"]);
    assert!(h.state.shopping_item_gate.held().is_none(), "sent once: nothing left");
    assert_eq!(h.spoken(), vec![question("chenith")], "nothing more is spoken");
    assert!(h.saved_known().is_empty(), "a question-mark send is not remembered");
    let unconfirmed: Vec<Value> = radiobox_common::span::test_capture_take()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|s| {
            s["stage"] == "shopping.item_check" && s["attrs"]["item_sent_unconfirmed"] == json!(true)
        })
        .collect();
    assert_eq!(unconfirmed.len(), 1, "spans: {unconfirmed:?}");
    assert_eq!(unconfirmed[0]["attrs"]["item_check"], json!("kev_held"));
    assert_eq!(unconfirmed[0]["attrs"]["item_p"], json!(0.2));
    assert_eq!(unconfirmed[0]["ok"], json!(true));
}

/// The bridge is down when "<item>?" is due: the failure is spoken, naming
/// the item — never silent.
// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/a-failed-question-mark-send-is-spoken
#[tokio::test]
async fn a_failed_question_mark_send_is_spoken_naming_the_item() {
    let _guard = env_guard();
    let h = harness(Opts {
        bridge: BridgeMode::Unreachable5xx,
        ..short(vec![ASK], vec![("chenith", 0.2)])
    })
    .await;
    h.listen("wakeword").await;
    h.wait_for_no_answer_runs(1, POLL).await;
    assert_eq!(h.sent(), vec!["chenith?"], "the send was tried");
    assert_eq!(
        h.spoken(),
        vec![
            question("chenith"),
            "I couldn't add chenith. I couldn't reach WhatsApp, please try again.".to_string()
        ]
    );
    assert!(h.saved_known().is_empty());
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/nobody-answers-a-never-item-is-not-sent
#[tokio::test]
async fn nobody_answers_a_never_item_sends_nothing() {
    let _guard = env_guard();
    let h = harness(short(vec!["add that to the shopping list."], vec![])).await;
    h.listen("wakeword").await;
    h.wait_for_no_answer_runs(1, POLL).await;
    assert_eq!(h.sent(), Vec::<String>::new());
    assert!(h.state.shopping_item_gate.held().is_none(), "the held never-item is dropped");
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/said-again-with-the-wake-word-cancels-the-held-item
#[tokio::test]
async fn a_new_spoken_shopping_add_with_the_wake_word_cancels_the_held_item() {
    let _guard = env_guard();
    // A wake turn, not a reply: no window is involved, and the long window
    // and grace keep the no-answer send far from racing it.
    let h = harness(long(vec![ASK, "add cheddar to the shopping list."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    assert!(h.state.shopping_item_gate.held().is_some());
    h.listen("wakeword").await;
    // Taken, so no "chenith?" can follow.
    assert!(h.state.shopping_item_gate.held().is_none());
    assert_eq!(h.sent(), vec!["cheddar"]);
}

// spec-pending (link on archive of shopping-item-check-ask-again): shopping-list-write/stop-with-the-wake-word-cancels-the-held-item
#[tokio::test]
async fn a_spoken_stop_with_the_wake_word_cancels_the_held_item() {
    let _guard = env_guard();
    let h = harness(short(vec![ASK, "stop."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    assert!(h.state.shopping_item_gate.held().is_some());
    h.listen("wakeword").await;
    assert!(h.state.shopping_item_gate.held().is_none(), "the stop took it");
    // Including after the window and the grace: the send runs and finds nothing.
    h.wait_for_no_answer_runs(1, POLL).await;
    assert_eq!(h.sent(), Vec::<String>::new());
    no_llm(&h);
}

#[tokio::test]
async fn stop_everything_with_the_wake_word_cancels_the_held_item() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "stop everything"], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    let body = h.listen("wakeword").await;
    assert_eq!(body["tool"], json!("stop_everything"), "body: {body}");
    assert!(h.state.shopping_item_gate.held().is_none(), "the stop took it");
    assert_eq!(h.sent(), Vec::<String>::new());
}

#[tokio::test]
async fn an_unrelated_turn_does_not_cancel_the_held_item() {
    let _guard = env_guard();
    let h = harness(short(vec![ASK, "thank you."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    let courtesy = h.listen("wakeword").await;
    assert_eq!(courtesy["ok"], json!(true), "body: {courtesy}");
    assert_eq!(h.wait_for_sends(1, POLL).await, vec!["chenith?"]);
}

/// The window opens only once the question has been spoken, and the wait for
/// an answer runs from then, not from when the item was held. The question
/// takes 3 s here, longer than window + grace (2.5 s): a wait run from the
/// hold would have sent "chenith?" before the reply (sent at once, with the
/// whole 2 s window still ahead of it) arrived.
#[tokio::test]
async fn the_no_answer_wait_runs_from_when_the_window_opens() {
    let _guard = env_guard();
    let h = harness(Opts {
        window: Duration::from_secs(2),
        grace: Duration::from_millis(500),
        speak_delay: Duration::from_secs(3),
        ..long(vec![ASK, "cheddar."], vec![("chenith", 0.2)])
    })
    .await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["cheddar"]);
    taken(&h).await;
}

/// A reply captured at the very end of the window reaches `/listen` after
/// the window it announced (still in ASR). Within the grace it is still this
/// question's answer. The reply comes 1 s after a 1 s window, 19 s before
/// the grace runs out.
#[tokio::test]
async fn a_reply_after_the_announced_window_but_within_the_grace_is_the_answer() {
    let _guard = env_guard();
    let h = harness(Opts {
        window: Duration::from_secs(1),
        grace: Duration::from_secs(20),
        ..long(vec![ASK, "cheddar."], vec![("chenith", 0.2)])
    })
    .await;
    let asked = h.listen("wakeword").await;
    assert_eq!(asked["result"]["followup_window_ms"], json!(1000), "body: {asked}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["cheddar"]);
    no_llm(&h);
    taken(&h).await;
}

// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-held-shopping-item-opens-the-shopping-item-question
/// The window is the shopping item question's; sanity for the helpers above.
#[tokio::test]
async fn the_question_opens_a_shopping_item_window() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK], vec![("chenith", 0.2)])).await;
    let body = h.listen("wakeword").await;
    h.still_listening(&body).await;
    assert_eq!(
        h.state.conversation.pending().await.map(|p| p.kind),
        Some(ClarificationKind::ShoppingItem)
    );
}

/// A newer wake supersedes the asking turn while its question is still being
/// spoken, so its window never opens. The question was asked and nobody
/// answered it: the Kev-held item still ends as "<item>?" (the newer turn is
/// not a shopping add, so it does not cancel it).
#[tokio::test]
async fn a_question_superseded_before_its_window_opened_still_ends_with_a_question_mark() {
    use tower::util::ServiceExt;
    let _guard = env_guard();
    let h = harness(Opts {
        speak_delay: Duration::from_secs(1),
        ..short(vec![ASK], vec![("chenith", 0.2)])
    })
    .await;
    let epoch = h.state.conversation.begin_turn().await;
    let app = radiobox_orchestrator::http::router(h.state.clone());
    let asking = tokio::spawn(app.oneshot(Harness::listen_request_with_epoch("wakeword", epoch)));
    // The question is being spoken (the Piper stub records it, then holds
    // for a second): a newer wake arrives now.
    let speaking = h.wait_until(POLL, || h.spoken().contains(&question("chenith"))).await;
    assert!(speaking, "the question was spoken");
    h.state.conversation.begin_turn().await;
    asking.await.unwrap().expect("listen response");
    assert!(h.state.conversation.pending().await.is_none(), "superseded: no window");
    assert_eq!(h.wait_for_sends(1, POLL).await, vec!["chenith?"]);
}

/// TV speech that mentions the BBC: the BBC keyword claim would take it and
/// hand it to a model. In this window only a claim that is fully resolved
/// without a model is a command, so it falls to the word cap.
// spec-pending (link on archive of shopping-item-check-ask-again): continued-conversation/a-keyword-only-claim-in-the-shopping-item-question-is-not-a-command
#[tokio::test]
async fn a_long_capture_mentioning_the_bbc_is_not_a_command_and_reaches_no_model() {
    let _guard = env_guard();
    let h = harness(long(
        vec![ASK, "and you can watch the whole series on bbc iplayer now."],
        vec![("chenith", 0.2)],
    ))
    .await;
    h.listen("wakeword").await;
    let body = h.listen("follow_up").await;
    h.still_listening(&body).await;
    assert_eq!(h.sent(), Vec::<String>::new());
    no_llm(&h);
}

/// A short reply only the Spotify keyword claim matches is not a command
/// here: it is framed as the item (steps 5/6).
#[tokio::test]
async fn a_short_reply_only_the_spotify_keyword_claims_is_the_item() {
    let _guard = env_guard();
    let h = harness(long(vec![ASK, "cheese on spotify."], vec![("chenith", 0.2)])).await;
    h.listen("wakeword").await;
    h.listen("follow_up").await;
    assert_eq!(h.sent(), vec!["cheese on spotify"]);
    no_llm(&h);
    taken(&h).await;
}
