//! Unit tests for the held-item slot and which turns the check applies to.
//! The behaviour end to end is in `tests/shopping_item_check_*.rs`.

use super::*;
use crate::skills::Channel;

fn gate(enabled: bool) -> ShoppingItemGate {
    let dir = tempfile::tempdir().unwrap();
    let settings = ShoppingItemCheckSettings {
        enabled,
        hold_below: 0.5,
        known_items_path: dir.path().join("known.txt"),
    };
    ShoppingItemGate::new(&settings, &RankerBackend::Gemma)
}

fn ctx(enabled: bool, channel: Channel) -> OrchestratorContext {
    let mut cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
    cfg.subsystems.shopping_item_check.enabled = enabled;
    OrchestratorContext::with_channel(ServerState::new(cfg).expect("state"), channel)
}

#[test]
fn only_a_spoken_turn_with_the_setting_on_is_checked() {
    let on = gate(true);
    let off = gate(false);
    assert!(on.applies(&ctx(true, Channel::Voice)));
    assert!(!on.applies(&ctx(true, Channel::Whatsapp)));
    assert!(!on.applies(&ctx(true, Channel::Say)));
    assert!(!off.applies(&ctx(false, Channel::Voice)));
}

#[test]
fn a_newer_hold_or_a_take_makes_an_older_no_answer_send_a_no_op() {
    let g = gate(true);
    let first = g.hold("chenith", ItemCheck::KevHeld(0.2), Uuid::new_v4());
    let second = g.hold("weeknd", ItemCheck::KevHeld(0.1), Uuid::new_v4());
    assert!(g.take_held_if(first).is_none(), "superseded");
    assert_eq!(g.held().unwrap().item, "weeknd");
    assert_eq!(g.take_held_if(second).unwrap().item, "weeknd");
    assert!(g.held().is_none());
    let third = g.hold("that", ItemCheck::Never, Uuid::new_v4());
    assert!(g.take_held().is_some());
    assert!(g.take_held_if(third).is_none(), "taken by an answer");
}

#[test]
fn the_question_names_the_item() {
    assert_eq!(question("chenith"), "I heard 'chenith'. What should I add?");
}

// ── the no-answer send: which hold it is for, and when it is due ────────

/// Two holds before the first turn arms its send: the first turn's item was
/// taken by the second (a new spoken shopping add), so the first turn arms
/// nothing — it must never pick up the second turn's item.
#[test]
fn a_turn_arms_the_no_answer_send_only_for_its_own_hold() {
    let g = gate(true);
    let (t1, t2) = (Uuid::new_v4(), Uuid::new_v4());
    g.hold("chenith", ItemCheck::KevHeld(0.2), t1);
    g.take_held(); // the second turn's spoken add takes the first item...
    let second = g.hold("blorp", ItemCheck::KevHeld(0.1), t2); // ...and holds its own
    assert_eq!(g.generation_for_turn(t1), None);
    assert_eq!(g.generation_for_turn(t2), Some(second));
}

fn timed(enabled: bool) -> ShoppingItemGate {
    gate(enabled).with_timing(Duration::from_secs(10), Duration::from_secs(3))
}

#[tokio::test(start_paused = true)]
async fn a_kev_held_item_is_due_only_after_the_window_and_the_grace() {
    let g = Arc::new(timed(true));
    let generation = g.hold("chenith", ItemCheck::KevHeld(0.2), Uuid::new_v4());
    let task = tokio::spawn({
        let g = g.clone();
        async move { no_answer_due(&g, generation).await }
    });
    tokio::time::sleep(Duration::from_millis(12_999)).await;
    assert!(!task.is_finished());
    assert!(g.held().is_some(), "still the question's: an answer can take it");
    tokio::time::sleep(Duration::from_millis(2)).await;
    let due = task.await.unwrap().expect("due");
    assert_eq!(due.item, "chenith");
    assert!(g.held().is_none());
}

#[tokio::test(start_paused = true)]
async fn an_answer_just_before_the_deadline_leaves_nothing_due() {
    let g = Arc::new(timed(true));
    let generation = g.hold("chenith", ItemCheck::KevHeld(0.2), Uuid::new_v4());
    let task = tokio::spawn({
        let g = g.clone();
        async move { no_answer_due(&g, generation).await }
    });
    tokio::time::sleep(Duration::from_millis(12_990)).await;
    g.take_held(); // the answer
    assert!(task.await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_never_item_is_dropped_not_due() {
    let g = Arc::new(timed(true));
    let generation = g.hold("that", ItemCheck::Never, Uuid::new_v4());
    assert!(no_answer_due(&g, generation).await.is_none());
    assert!(g.held().is_none(), "dropped");
}

/// `/listen` holds the question's window open past its spoken length by the
/// grace, so a reply still in ASR at the deadline is the answer; no other
/// window changes.
#[test]
fn only_the_shopping_item_window_takes_a_late_reply() {
    let mut cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
    cfg.subsystems.shopping_item_check.enabled = true;
    let state = ServerState::new(cfg).expect("state");
    assert_eq!(
        late_reply_grace(&state, ClarificationKind::ShoppingItem),
        NO_ANSWER_GRACE
    );
    for kind in [ClarificationKind::PickFrom, ClarificationKind::RepeatThat, ClarificationKind::Continuation] {
        assert_eq!(late_reply_grace(&state, kind), Duration::ZERO, "{kind:?}");
    }
}

#[tokio::test]
async fn remember_saves_the_item_without_blocking_and_a_failed_write_is_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("known.txt");
    let settings = ShoppingItemCheckSettings {
        enabled: true,
        hold_below: 0.5,
        known_items_path: path.clone(),
    };
    let g = ShoppingItemGate::new(&settings, &RankerBackend::Gemma);
    g.remember("Halloumi").await;
    g.remember("halloumi").await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "halloumi\n");
    // A directory where the file should be: the write fails, quietly.
    let bad = dir.path().join("as-dir");
    std::fs::create_dir(&bad).unwrap();
    let settings = ShoppingItemCheckSettings { known_items_path: bad, ..settings };
    let g = ShoppingItemGate::new(&settings, &RankerBackend::Gemma);
    g.remember("zopf").await;
    assert!(g.known.lock().unwrap().contains("zopf"));
}

/// Many remembers in flight at once: one well-formed line each (each line is
/// one write, and the writes are serialised).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_remembers_leave_one_whole_line_each() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("known.txt");
    let settings = ShoppingItemCheckSettings {
        enabled: true,
        hold_below: 0.5,
        known_items_path: path.clone(),
    };
    let g = Arc::new(ShoppingItemGate::new(&settings, &RankerBackend::Gemma));
    let items: Vec<String> = (0..64).map(|i| format!("item number {i} with a longer name")).collect();
    let tasks: Vec<_> = items
        .iter()
        .cloned()
        .map(|item| {
            let g = g.clone();
            tokio::spawn(async move { g.remember(&item).await })
        })
        .collect();
    for t in tasks {
        t.await.unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort();
    let mut want: Vec<&str> = items.iter().map(String::as_str).collect();
    want.sort();
    assert_eq!(lines, want);
    assert!(text.ends_with('\n'));
}
