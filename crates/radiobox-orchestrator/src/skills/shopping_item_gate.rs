//! The shopping item check, wired into behaviour
//! (.scratch/shopping-list-mishearing/02, openspec change
//! `shopping-item-check-ask-again`, unit B).
//!
//! [`ShoppingItemGate`] holds what the check needs at run time: the settings,
//! the known items, the Kev client (only when the ranker backend is Kev; no
//! second URL setting) and the one held item. [`before_send`] is what the
//! shopping skill calls before a spoken add is sent:
//!
//! - first attempt: `known` / `kev_ok` / `kev_unavailable` are sent; `never` /
//!   `kev_held` send nothing, ask "I heard '<item>'. What should I add?" and
//!   open a [`ClarificationKind::ShoppingItem`] window;
//! - second attempt (the reply to that question): everything but `never` is
//!   sent and remembered; `never` is not sent and the box says so.
//!
//! Nobody answers: [`spawn_no_answer_send`], armed by `/listen` when it opens
//! the question's window (after the question is spoken), waits out the window
//! plus a grace and, if the item is still held, sends a `kev_held` item as
//! "<item>?" (nothing spoken, not remembered) and drops a `never` item. A new spoken
//! shopping add, an answer, a stop or a dismissal takes the held item first.
//! The held item lives in memory only: a restart loses it (accepted).
//!
//! Spoken turns only: a typed WhatsApp turn and `/say` arrive on a channel
//! that cannot open a window (`Channel::can_open_follow_up_window`), and a
//! direct `/mcp/tools/add_to_shopping_list` call never reaches the skill.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radiobox_common::span::{current_turn_id, run_with_turn_id, SpanGuard};
use radiobox_voice::kev::{KevConfig, KevRanker};
use radiobox_voice::skill::{Clarification, ClarificationKind, FollowUp, IntentVia};
use radiobox_voice::SkillOutcome;
use serde_json::{json, Value};
use uuid::Uuid;

use super::shopping_item_check::{
    append_line, check, ItemCheck, ItemJudge, KnownItems, ShoppingItemCheckSettings,
};
use super::OrchestratorContext;
use crate::ranker_backend::RankerBackend;
use crate::server::ServerState;

/// How long the question's window stays open.
pub const ASK_WINDOW: Duration = Duration::from_secs(10);

/// How long past the question's window a reply is still its answer: a reply
/// captured at the very end of the window is still in ASR when the window
/// ends. `/listen` holds the window open this much longer than it tells the
/// satellite ([`late_reply_grace`]), and the no-answer send waits it out.
pub const NO_ANSWER_GRACE: Duration = Duration::from_secs(3);

/// What the box says when a never-item is said a second time.
pub const NOTHING_ADDED: &str = "Sorry, I didn't catch that. Nothing was added.";

/// The question asked about a held item.
pub fn question(item: &str) -> String {
    format!("I heard '{item}'. What should I add?")
}

/// The item the box asked about and is waiting on.
#[derive(Debug, Clone)]
pub struct HeldItem {
    /// The item as it would be sent (`whatsapp::normalize_item`).
    pub item: String,
    pub check: ItemCheck,
    /// Which hold this is: a later hold, or a take, makes an older
    /// no-answer task a no-op.
    generation: u64,
    /// The asking turn, for the no-answer send's span.
    turn_id: Uuid,
}

/// No Kev backend configured: every question is unavailable.
struct NoKev;

impl ItemJudge for NoKev {
    fn real_item_p(
        &self,
        _item: &str,
    ) -> impl std::future::Future<Output = anyhow::Result<f64>> + Send {
        async { Err(anyhow::anyhow!("no Kev backend (RADIOBOX_RANKER_BACKEND is not kev)")) }
    }
}

pub struct ShoppingItemGate {
    settings: ShoppingItemCheckSettings,
    known: Mutex<KnownItems>,
    kev: Option<KevRanker>,
    held: Mutex<Option<HeldItem>>,
    generation: AtomicU64,
    window: Duration,
    grace: Duration,
    /// No-answer sends that have run to the end (sent, failed, or found
    /// nothing to send). Diagnostic and test seam.
    no_answer_runs: AtomicU64,
    /// One state-file append at a time.
    appending: tokio::sync::Mutex<()>,
}

impl ShoppingItemGate {
    /// The gate for these settings; Kev only when the ranker backend is Kev.
    pub fn new(settings: &ShoppingItemCheckSettings, ranker: &RankerBackend) -> Self {
        let kev = match ranker {
            RankerBackend::Kev(kev) => KevRanker::new(&KevConfig {
                base_url: kev.url.clone(),
                timeout: kev.timeout,
            })
            .map_err(|err| {
                tracing::warn!(error = %err, "no Kev client for the shopping item check")
            })
            .ok(),
            RankerBackend::Gemma => None,
        };
        Self {
            settings: settings.clone(),
            known: Mutex::new(KnownItems::load(&settings.known_items_path)),
            kev,
            held: Mutex::new(None),
            generation: AtomicU64::new(0),
            window: ASK_WINDOW,
            grace: NO_ANSWER_GRACE,
            no_answer_runs: AtomicU64::new(0),
            appending: tokio::sync::Mutex::new(()),
        }
    }

    /// Test seam: the question window and the no-answer grace.
    pub fn with_timing(mut self, window: Duration, grace: Duration) -> Self {
        self.window = window;
        self.grace = grace;
        self
    }

    /// Whether this turn's add is checked: the setting is on and the turn is
    /// spoken (its channel can ask and hear the answer).
    pub fn applies(&self, ctx: &OrchestratorContext) -> bool {
        self.settings.enabled && ctx.channel.can_open_follow_up_window()
    }

    async fn check(&self, item: &str) -> ItemCheck {
        // A snapshot, so no lock is held across the Kev call.
        let known = self.known.lock().expect("known items lock").clone();
        let hold_below = self.settings.hold_below;
        match &self.kev {
            Some(kev) => check(item, &known, kev, hold_below).await,
            None => check(item, &known, &NoKev, hold_below).await,
        }
    }

    /// Remember a confirmed item. Known at once; the state-file append runs
    /// off the async runtime, after the lock is released. A failed write is
    /// logged, never an error.
    pub async fn remember(&self, item: &str) {
        let (path, new) = {
            let mut known = self.known.lock().expect("known items lock");
            (known.path().to_path_buf(), known.insert(item))
        };
        let Some(new) = new else {
            return;
        };
        let _one_at_a_time = self.appending.lock().await;
        let saved = tokio::task::spawn_blocking({
            let path = path.clone();
            move || append_line(&path, &new)
        })
        .await;
        match saved {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::warn!(path = %path.display(), error = %err,
                "could not save a known shopping item"),
            Err(err) => tracing::warn!(error = %err, "known shopping item save task failed"),
        }
    }

    /// How many no-answer sends have run to the end.
    pub fn no_answer_runs(&self) -> u64 {
        self.no_answer_runs.load(Ordering::SeqCst)
    }

    /// The held item, if any.
    pub fn held(&self) -> Option<HeldItem> {
        self.held.lock().expect("held item lock").clone()
    }

    /// Take the held item: an answer, a stop or dismissal, or a new spoken
    /// shopping add. The pending no-answer send then does nothing.
    pub fn take_held(&self) -> Option<HeldItem> {
        self.held.lock().expect("held item lock").take()
    }

    fn hold(&self, item: &str, check: ItemCheck, turn_id: Uuid) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *self.held.lock().expect("held item lock") = Some(HeldItem {
            item: item.to_string(),
            check,
            generation,
            turn_id,
        });
        generation
    }

    /// The generation of the item `turn_id` itself held, if it is still held.
    /// Keyed by the asking turn, so a turn can never arm a send for an item a
    /// later turn held.
    fn generation_for_turn(&self, turn_id: Uuid) -> Option<u64> {
        let held = self.held.lock().expect("held item lock");
        held.as_ref()
            .filter(|h| h.turn_id == turn_id)
            .map(|h| h.generation)
    }

    fn take_held_if(&self, generation: u64) -> Option<HeldItem> {
        let mut held = self.held.lock().expect("held item lock");
        match held.as_ref() {
            Some(h) if h.generation == generation => held.take(),
            _ => None,
        }
    }
}

/// What [`before_send`] decided for a spoken add.
pub(crate) enum Gated {
    /// Send as today; `remember` the item once the bridge accepted it.
    Send { remember: bool },
    /// Send nothing: this outcome is the turn (the question, or the sorry).
    Reply(SkillOutcome),
}

/// Check a spoken add before it is sent. `None` when the check does not
/// apply (setting off, not a spoken turn) or the item is not sendable at all
/// (today's validation error follows): the caller then runs exactly as
/// before.
pub(crate) async fn before_send(ctx: &OrchestratorContext, raw_item: &str) -> Option<Gated> {
    let gate = &ctx.state.shopping_item_gate;
    if !gate.applies(ctx) {
        return None;
    }
    let attempt: i64 = if ctx.shopping_item_reply { 2 } else { 1 };
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    // Not sendable at all (empty, one character): a first attempt keeps
    // today's validation error; as the question's answer it is a never-item.
    let Some(item) = crate::whatsapp::normalize_item(raw_item) else {
        if attempt == 1 {
            return None;
        }
        let item = raw_item.trim().to_string();
        log_check(turn_id, &item, ItemCheck::Never, attempt, false, true);
        return Some(nothing_added(ctx, &item).await);
    };
    // The speaker said it again (or this is the question's answer): the
    // earlier held item is no longer waited on.
    gate.take_held();
    let check = gate.check(&item).await;
    log_check(turn_id, &item, check, attempt, false, true);
    let held = matches!(check, ItemCheck::Never | ItemCheck::KevHeld(_));
    if attempt == 1 && held {
        gate.hold(&item, check, turn_id);
        return Some(Gated::Reply(ask_outcome(&item, check, gate.window)));
    }
    if attempt == 2 && check == ItemCheck::Never {
        return Some(nothing_added(ctx, &item).await);
    }
    Some(Gated::Send {
        remember: attempt == 2 || matches!(check, ItemCheck::KevOk(_)),
    })
}

/// A never-item as the question's answer: nothing sent, the box says so.
async fn nothing_added(ctx: &OrchestratorContext, item: &str) -> Gated {
    let tts = crate::confirmation::dispatch_confirmation(&ctx.state, NOTHING_ADDED).await;
    let never = ItemCheck::Never.as_str();
    let mut result = json!({ "item": item, "item_check": never, "sent": false });
    if let (Some(tts), Value::Object(map)) = (tts, &mut result) {
        map.insert("tts".to_string(), serde_json::to_value(tts).unwrap_or(Value::Null));
    }
    Gated::Reply(outcome(result, None, item))
}

fn outcome(result: Value, follow_up: Option<FollowUp>, item: &str) -> SkillOutcome {
    SkillOutcome {
        reply_text: None,
        via: IntentVia::Regex,
        tool: None,
        result,
        confirmation: None,
        activation_args: json!({ "item": item }),
        attributed_skill: Some("shopping-list"),
        follow_up,
    }
}

/// Nothing sent; the `/listen` executor speaks the question and opens the
/// window (`confirmation: None`, as `bbc_clarify_outcome`).
fn ask_outcome(item: &str, check: ItemCheck, window: Duration) -> SkillOutcome {
    let clarification = Clarification {
        skill: "shopping-list".to_string(),
        kind: ClarificationKind::ShoppingItem,
        candidates: Vec::new(),
        original_query: item.to_string(),
        prompt_spoken: question(item),
        rounds_used: 0,
        on_dismiss: None,
    };
    let result = json!({ "item": item, "item_check": check.as_str(), "sent": false });
    let follow_up = FollowUp {
        window_ms: window.as_millis() as u64,
        clarification,
    };
    outcome(result, Some(follow_up), item)
}

/// The `shopping.item_check` span (and log line) for one checked item.
fn log_check(
    turn_id: Uuid,
    item: &str,
    check: ItemCheck,
    attempt: i64,
    unconfirmed: bool,
    ok: bool,
) {
    let mut span = SpanGuard::start("orchestrator", "shopping.item_check", turn_id)
        .attr("item_check", check.as_str())
        .attr("item_attempt", attempt);
    if let Some(p) = check.p() {
        span.set_attr("item_p", p);
    }
    if unconfirmed {
        span.set_attr("item_sent_unconfirmed", true);
    }
    span.end(ok);
    tracing::info!(
        item = %item,
        item_check = check.as_str(),
        item_p = ?check.p(),
        item_attempt = attempt,
        item_sent_unconfirmed = unconfirmed,
        "shopping.item_check"
    );
}

/// How much longer than its spoken window `/listen` keeps a window of `kind`
/// open to replies: the grace for the shopping item question, nothing for
/// any other window.
pub fn late_reply_grace(state: &ServerState, kind: ClarificationKind) -> Duration {
    if kind == ClarificationKind::ShoppingItem {
        state.shopping_item_gate.grace
    } else {
        Duration::ZERO
    }
}

/// Called by `/listen` once the asking turn `turn_id` has spoken the
/// question and tried to open its window. If that turn's own item is still
/// held, arm the no-answer send for it; `false` when there is nothing to arm
/// (a later spoken shopping add already took it). Armed whether or not the
/// window opened: a question superseded before its window opened was asked
/// and not answered, so a Kev-held item still ends as "<item>?" — unless a
/// spoken shopping add takes it first, which the wait leaves time for.
pub fn spawn_no_answer_send(state: Arc<ServerState>, turn_id: Uuid) -> bool {
    let gate = state.shopping_item_gate.clone();
    let Some(generation) = gate.generation_for_turn(turn_id) else {
        return false;
    };
    // Detached on purpose: the asking turn's response goes out now and the
    // send is due long after it. Nothing awaits or aborts the task; taking
    // the held item (the generation check) is what calls it off, and a
    // restart losing it is accepted. It runs under the asking turn's id so
    // its bridge and speech log lines join that turn.
    tokio::spawn(run_with_turn_id(turn_id, async move {
        if let Some(held) = no_answer_due(&gate, generation).await {
            send_unconfirmed(&state, held).await;
        }
        gate.no_answer_runs.fetch_add(1, Ordering::SeqCst);
    }));
    true
}

/// A spoken stop (a playback stop or stop-everything) while an item is
/// held takes it, as a new spoken shopping add does: the speaker said stop
/// over the question. Any other turn leaves it held.
pub(crate) fn spoken_stop(ctx: &OrchestratorContext) {
    let gate = &ctx.state.shopping_item_gate;
    if gate.applies(ctx) && gate.take_held().is_some() {
        tracing::info!("shopping item check: a spoken stop dropped the held item");
    }
}

/// Wait out the window plus the grace, then take the item if it is still
/// this hold. Due only for a `kev_held` item; a `never` item is dropped.
async fn no_answer_due(gate: &ShoppingItemGate, generation: u64) -> Option<HeldItem> {
    tokio::time::sleep(gate.window + gate.grace).await;
    gate.take_held_if(generation)
        .filter(|held| matches!(held.check, ItemCheck::KevHeld(_)))
}

/// Send "<item>?". A failed send is spoken like a failed add, naming the
/// item ("I couldn't add chenith. I couldn't reach WhatsApp, ..."): delivery
/// failure is never silent, even with nobody waiting on the question.
async fn send_unconfirmed(state: &Arc<ServerState>, held: HeldItem) {
    let sent = crate::http::send_shopping_item_unconfirmed(state, &held.item).await;
    if let Err(err) = &sent {
        tracing::warn!(item = %held.item, error = ?err, "unconfirmed shopping item not sent");
        let line = format!(
            "I couldn't add {}. {}",
            held.item,
            crate::http::spoken_error_message(err)
        );
        crate::conversation::with_warmup_eligible(crate::confirmation::speak_error(state, &line))
            .await;
    }
    log_check(held.turn_id, &held.item, held.check, 1, true, sent.is_ok());
}

#[cfg(test)]
#[path = "shopping_item_gate_tests.rs"]
mod tests;
