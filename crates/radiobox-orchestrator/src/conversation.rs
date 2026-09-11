//! Single-owner entity for the conversation in progress: the wake →
//! listen → resolve → resume → (later) follow-up sequence.
//!
//! Before this module landed, a turn existed only as (a) transient pure
//! decisions on the satellite, (b) a token + intent enum here, and (c) a
//! write-only `turn_id` trace label. No actor owned "which turn is live",
//! which produced overlapping spoken responses when a slow turn collided
//! with an impatient retry.
//!
//! `Conversation` collapses the listen-window state into one struct with
//! one lock domain and reserves the shape for the wider entity: a
//! per-turn `epoch` (the override/liveness axis), a `SessionId` (the
//! "same conversation?" axis), a coarse `Phase`, and the coalesce
//! evidence (`last_turn`). The conversational fields (`pending`,
//! `AwaitingFollowUp`, `deadline`) land **dormant** this change — defined
//! but never activated; a later, gated change wires the no-wake follow-up
//! window onto them. Every entry point that observes or mutates
//! listen-window state reaches it through this module.
//!
//! This struct absorbs the former `ListenWindow`. The duck/resume
//! invariants (formerly D1–D5 of the archived
//! `playback-intent-state-machine` design) are preserved verbatim:
//!
//! 1. **Atomic token claim.** `start` mints the next token AND transitions
//!    the intent under one `Mutex<ConversationState>` lock — there is no
//!    window where the token is live but the intent says otherwise.
//! 2. **Duck iff we will restore.** The chime duck flag (`chime_ducked`)
//!    lives in `ConversationState`, not on `ChimeCoordinator`. Restore
//!    only POSTs when the flag was set, so a chime-not-active turn cannot
//!    accidentally restore a sink that was never ducked.
//! 3. **End-of-listen is single-fire per window.** `end_listen_inner`
//!    atomically claims-and-clears `ConversationState.current`. Subsequent
//!    callers (cancel + watchdog, cancel + /listen, duplicate cancels)
//!    see `current == None` and bail.
//! 4. **Watchdog is fire-and-forget; token CAS is the safety mechanism.**
//!    Spawn the watchdog in `start`. When it wakes, it calls
//!    `end_listen_inner(state, Some(token))`. If `complete` or `cancel`
//!    ran first, `ConversationState.current` no longer matches and the
//!    watchdog is a no-op. No `JoinHandle` / `AbortHandle` plumbing.
//! 5. **Resume target is the captured prior provider.** A skill call
//!    during a listen window (`note_provider_playing`) overwrites
//!    `ListenDucked → Playing`; `end_listen_inner` then sees `Playing`
//!    and skips the resume, so the just-dispatched skill's playback
//!    stands.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use uuid::Uuid;

use crate::chime::ChimeCoordinator;
use crate::server::ServerState;
use crate::spotify::Provider;

pub mod intent {
    use crate::spotify::Provider;

    #[derive(Debug, Clone, Copy)]
    pub enum PlaybackIntent {
        /// Boot state — no provider has played in this session.
        Idle,
        /// A provider is actively playing.
        Playing,
        /// `/listening/start` paused a previously-playing provider; a
        /// resume is owed at end-of-listen. `prior` is informational
        /// (used for logging only — `end_listen_inner` reads the current
        /// provider at resume time). `token` is the listen window this
        /// duck belongs to; end-of-listen compare-and-swaps on it to
        /// avoid stomping on a back-to-back fresh duck.
        ListenDucked { prior: PriorState, token: u64 },
        /// The user explicitly stopped or paused playback. No automatic
        /// resume permitted until the user issues a new play/resume.
        UserStopped,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct PriorState {
        pub provider: Provider,
    }
}

pub use intent::{PlaybackIntent, PriorState};

/// Listen-window token. Monotonic, minted by `Conversation::start`. This
/// is the duck/resume CAS token; it is distinct from [`Epoch`] (the
/// per-turn override axis introduced alongside it).
pub type ListenToken = u64;

/// Conversation/session identity. Minted fresh on a wake; survives
/// follow-up turns within one conversation (follow-ups are dormant this
/// change). Distinct from [`Epoch`]: `SessionId` answers "is this the
/// SAME conversation?" (dedup, context-carry); `Epoch` answers "does this
/// SUPERSEDE that?" (liveness, override, playback gate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionId(pub u64);

/// Per-turn liveness / override token. Monotonic `u64`, bumped per turn
/// at wake-detect; a higher epoch supersedes a lower one and the
/// satellite mirrors the active epoch to gate playback.
pub type Epoch = u64;

tokio::task_local! {
    /// The epoch of the turn currently being handled on this task. Seeded
    /// by [`with_turn_epoch`] at `/listen` entry from the epoch the
    /// satellite echoed up, then `set` once the multipart is parsed. Read
    /// by the dispatch clients ([`crate::satellite_client::SatelliteClient::play_canned`]
    /// stamps it on `/play-canned`; the Piper path gates on it) so a turn
    /// carries *its own* epoch to dispatch rather than reading the live —
    /// possibly already-superseded — `Conversation` epoch. Mirrors the
    /// existing `current_turn_id` task-local. `0` means "unstamped"
    /// (CLI/`/say`/old-satellite paths) and is never gated.
    static TURN_EPOCH: std::cell::Cell<Epoch>;
}

/// Run `f` with a turn-epoch slot in scope (initialised to `0`). The
/// epoch is filled in via [`set_turn_epoch`] once `/listen` has parsed it.
pub async fn with_turn_epoch<F>(f: F) -> F::Output
where
    F: std::future::Future,
{
    TURN_EPOCH.scope(std::cell::Cell::new(0), f).await
}

tokio::task_local! {
    /// True while handling a NON-WAKE spoken turn (WhatsApp-initiated TTS,
    /// `/say`) — one with no preceding wake word, and therefore no
    /// satellite wake-time speaker warm-up. wake-speaker-warmup reads this in
    /// the confirmation dispatch to decide whether the reply needs a warm-up
    /// lead-in prepended (see [`crate::confirmation`]). Unset (the default,
    /// i.e. wake turns and CLI) means "no lead-in — the wake warm-up covered
    /// it".
    static WARMUP_ELIGIBLE: bool;
}

/// Run `f` inside a scope marked as a non-wake spoken turn eligible for a
/// warm-up lead-in. Wrap the WhatsApp / `/say` dispatch so any nested
/// `dispatch_confirmation` (skills speak from within the router) sees it.
pub async fn with_warmup_eligible<F>(f: F) -> F::Output
where
    F: std::future::Future,
{
    WARMUP_ELIGIBLE.scope(true, f).await
}

/// True iff the current task is inside a [`with_warmup_eligible`] scope.
pub fn warmup_eligible() -> bool {
    WARMUP_ELIGIBLE.try_with(|v| *v).unwrap_or(false)
}

/// Record this turn's epoch into the enclosing [`with_turn_epoch`] scope.
/// No-op outside such a scope.
pub fn set_turn_epoch(epoch: Epoch) {
    let _ = TURN_EPOCH.try_with(|c| c.set(epoch));
}

/// Coalesce epoch promotions (Group 5 / design Decision 8). When a re-ask
/// coalesces with a still-resolving turn, that turn's answer must survive
/// the satellite gate even though the re-ask's wake already advanced the
/// active epoch. We record `from -> to` here (keyed by the in-flight turn's
/// original epoch) and remap it transparently in [`current_turn_epoch`], so
/// the still-running turn dispatches its answer under the newer epoch with NO
/// call-site changes. A map (not a single slot) so concurrent in-flight turns
/// each get an independent promotion. Lazily initialised — `HashMap::new` is
/// not const.
/// Upper bound on how long a turn may sit `Resolving` and still be a valid
/// coalesce target. Covers the slow LLM-fallthrough path (~30 s wake timeout);
/// beyond it the turn is treated as abandoned so a re-ask is not dropped
/// forever against a dead echo.
const COALESCE_MAX_AGE: Duration = Duration::from_secs(30);

static EPOCH_PROMOTIONS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<Epoch, Epoch>>,
> = std::sync::OnceLock::new();

fn epoch_promotions() -> &'static std::sync::Mutex<std::collections::HashMap<Epoch, Epoch>> {
    EPOCH_PROMOTIONS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn set_epoch_promotion(from: Epoch, to: Epoch) {
    if let Ok(mut p) = epoch_promotions().lock() {
        p.insert(from, to);
    }
}

fn clear_epoch_promotion_for(epoch: Epoch) {
    if let Ok(mut p) = epoch_promotions().lock() {
        p.remove(&epoch);
    }
}

/// The current turn's effective epoch, or `0` when not inside a
/// [`with_turn_epoch`] scope (treated as "unstamped" — never gated). A
/// coalesce promotion transparently remaps the raw task-local epoch to the
/// promoted one, so a coalesced-into turn's answer dispatches (canned and
/// Piper alike) under the newer epoch and survives the gate.
pub fn current_turn_epoch() -> Epoch {
    let raw = TURN_EPOCH.try_with(|c| c.get()).unwrap_or(0);
    if raw == 0 {
        return 0;
    }
    if let Ok(p) = epoch_promotions().lock() {
        if let Some(&to) = p.get(&raw) {
            return to;
        }
    }
    raw
}

/// Normalise an utterance for coalesce matching: lowercased, with internal
/// whitespace collapsed and ends trimmed. This is the "exact vs normalised"
/// knob (design Open Questions) — starting normalised; a false negative
/// costs one extra turn, strictly better than two overlapping answers.
fn normalize_utterance(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Coarse conversation phase. `AwaitingFollowUp` is reached while a
/// no-wake follow-up window is open (`pending` populated, `deadline`
/// armed); it is set by [`Conversation::open_follow_up`] and cleared by
/// [`Conversation::close_follow_up`]. `Active` stays dormant this change —
/// the `allow(dead_code)` is scoped to that one unused variant so an
/// accidentally-unused `Idle`/`AwaitingFollowUp` still warns.
#[derive(Debug, Clone)]
pub enum Phase {
    Idle,
    #[allow(dead_code)]
    Active {
        turn_id: Uuid,
    },
    AwaitingFollowUp,
}

/// Outcome of the most recent turn, used as coalesce evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    /// Still computing (resolver / LLM fallthrough in flight).
    Resolving,
    /// Produced a result.
    Resolved,
    /// Failed.
    Failed,
}

/// Echo of the most recent turn: its (normalized) utterance, current
/// outcome, the epoch it was minted under, and when it was recorded. The
/// coalesce guard compares a new capture's utterance against this while the
/// turn is still `Resolving`.
#[derive(Debug, Clone)]
pub struct TurnEcho {
    pub utterance: String,
    pub outcome: TurnOutcome,
    pub epoch: Epoch,
    pub at: Instant,
}

// The follow-up clarification payload types live in `radiobox-voice`
// alongside `SkillOutcome` (a skill produces them), and the `Conversation`
// entity stores a `Clarification` verbatim as its `pending` field. Re-export
// them here so `conversation::Clarification` etc. read naturally at the
// orchestrator's entity boundary.
pub use radiobox_voice::skill::{Candidate, Clarification, ClarificationKind};

struct ConversationState {
    // --- duck/resume liveness (absorbed from ListenWindow; unchanged) ---
    counter: u64,
    current: Option<u64>,
    intent: PlaybackIntent,
    /// `/listening/start` attenuated the chime sink for this wake/listen
    /// turn (chime-active path). Cleared on `complete` / `cancel` after
    /// the chime restore POST.
    chime_ducked: bool,

    // --- conversation identity ---
    /// "Same conversation?" axis. Minted fresh per wake in `begin_turn`.
    id: SessionId,
    /// "Does this supersede?" axis. Bumped per turn in `begin_turn`; a
    /// higher epoch supersedes a lower one.
    epoch: Epoch,
    /// Coarse phase. `AwaitingFollowUp` while a follow-up window is open;
    /// `Idle` otherwise (`Active` stays dormant this change).
    phase: Phase,
    /// Follow-up deadline. `Some` while a follow-up window is open; bounds
    /// the no-wake capture.
    deadline: Option<Instant>,
    /// Pending no-wake follow-up. `Some` ⇔ `phase == AwaitingFollowUp`.
    pending: Option<Clarification>,
    /// Most-recent-turn echo for the coalesce guard (utterance + outcome +
    /// epoch). Set when a turn begins resolving; read by `try_coalesce`.
    last_turn: Option<TurnEcho>,
}

impl ConversationState {
    fn new() -> Self {
        Self {
            counter: 0,
            current: None,
            intent: PlaybackIntent::Idle,
            chime_ducked: false,
            id: SessionId(0),
            epoch: 0,
            phase: Phase::Idle,
            deadline: None,
            pending: None,
            last_turn: None,
        }
    }
}

/// The conversation in progress. Holds the listen-window duck/resume
/// state machine (absorbed from `ListenWindow`) plus the reserved
/// identity shape, behind one `Mutex` lock domain.
pub struct Conversation {
    state: Mutex<ConversationState>,
    chime: Arc<ChimeCoordinator>,
    watchdog_ms: u64,
}

impl Conversation {
    pub fn new(chime: Arc<ChimeCoordinator>, watchdog_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ConversationState::new()),
            chime,
            watchdog_ms,
        })
    }

    /// Mint the next listen-window token, transition `Playing →
    /// ListenDucked{prior, token}` (other states are preserved), and arm
    /// the watchdog — all under one lock. Returned token is echoed to the
    /// satellite for `/listen` and `/listening/cancel`.
    pub async fn start(self: &Arc<Self>, state: &Arc<ServerState>) -> ListenToken {
        let provider = *state.current_provider.read().await;
        let token = {
            let mut s = self.state.lock().await;
            s.counter += 1;
            let token = s.counter;
            s.current = Some(token);
            if matches!(s.intent, PlaybackIntent::Playing) {
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState { provider },
                    token,
                };
            }
            token
        };

        let me = self.clone();
        let state_for_watchdog = state.clone();
        let watchdog_ms = self.watchdog_ms;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(watchdog_ms)).await;
            // safety: token CAS — see module doc (invariant 4). If
            // `complete` or `cancel` ran first, `current` no longer
            // matches and `end_listen_inner` is a no-op.
            let still_active = {
                let s = me.state.lock().await;
                s.current == Some(token)
            };
            if still_active {
                tracing::warn!(
                    token,
                    watchdog_ms,
                    "listen_watchdog_fired; treating listen window as abandoned"
                );
                me.end_listen_inner(&state_for_watchdog, Some(token)).await;
            } else {
                tracing::debug!(
                    token,
                    "listen_watchdog_stale; another end path already closed the window"
                );
            }
        });

        token
    }

    /// Begin a new turn at wake-detect: bump the per-turn `epoch` (the
    /// override/liveness axis) and mint a fresh `SessionId` (the
    /// "same conversation?" axis). Called once per `/listening/start`,
    /// in BOTH the chime-active and playback-duck branches, before any
    /// token/duck logic. Returns the new epoch to echo down to the
    /// satellite. Follow-up turns reusing a session are dormant this
    /// change, so every wake is a new session here.
    ///
    /// Decision: EVERY `/listening/start` consumes an epoch and a session,
    /// including a barge-in that then goes silent and never POSTs `/listen`
    /// (the next genuine turn simply inherits the next number). Epochs are
    /// cheap monotonic counters and only relative ordering matters, so
    /// "wasting" one on a silent/timeout turn is harmless. `epoch` and `id`
    /// advance in lockstep this change (they diverge only when follow-up
    /// turns — dormant — reuse a session under a new epoch).
    pub async fn begin_turn(&self) -> Epoch {
        let mut s = self.state.lock().await;
        s.epoch += 1;
        s.id = SessionId(s.id.0 + 1);
        // Barge-in supersede: a fresh wake abandons any open follow-up
        // window — the new conversation wins over the outstanding question.
        s.pending = None;
        s.deadline = None;
        s.phase = Phase::Idle;
        s.epoch
    }

    /// Open a no-wake follow-up window: record the outstanding
    /// `clarification` as `pending`, arm the `deadline`, and move `phase`
    /// to `AwaitingFollowUp` — all under the single lock so `pending` and
    /// `phase` are never observed out of step.
    ///
    /// Epoch-gated: `turn_epoch` is the epoch the originating turn ran
    /// under (the value echoed up at `/listen`). A skill's LLM dispatch
    /// takes O(seconds); if a barge-in advanced the live epoch while the
    /// turn was resolving, this turn has been superseded and MUST NOT
    /// re-open a window on the new conversation — returns `false` and does
    /// nothing. `turn_epoch == 0` (unstamped CLI/`/say`/old-satellite
    /// path) is never gated, mirroring the coalesce/`begin_resolving`
    /// convention. Returns `true` iff the window was opened.
    pub async fn open_follow_up(
        &self,
        clarification: Clarification,
        deadline: Instant,
        turn_epoch: Epoch,
    ) -> bool {
        // A closed clarification (one whose kind admits `answer{id}`) MUST
        // carry candidates — otherwise every in-context answer is silently
        // discarded by `classify`. Catch the skill bug at the open site.
        debug_assert!(
            clarification.kind.is_open() || !clarification.candidates.is_empty(),
            "a closed clarification ({:?}) must carry candidates",
            clarification.kind
        );
        let mut s = self.state.lock().await;
        if turn_epoch != 0 && s.epoch != turn_epoch {
            // Superseded by a barge-in between dispatch and now — drop.
            return false;
        }
        s.pending = Some(clarification);
        s.deadline = Some(deadline);
        s.phase = Phase::AwaitingFollowUp;
        true
    }

    /// Close the follow-up window: clear `pending`/`deadline` and return
    /// `phase` to `Idle`. Idempotent — closing an already-closed window is
    /// a no-op. Called on a resolved reply, a dismissal, a stop, deadline
    /// expiry, or a supersede.
    pub async fn close_follow_up(&self) {
        let mut s = self.state.lock().await;
        s.pending = None;
        s.deadline = None;
        s.phase = Phase::Idle;
    }

    /// Bump the per-turn `epoch` WITHOUT minting a new `SessionId` — the
    /// resolved follow-up reply runs as a new turn in the SAME conversation
    /// (design: class-2/class-3 resolution). Closes the follow-up window in
    /// the same lock acquisition. Returns the new epoch to echo to dispatch.
    pub async fn begin_follow_up_turn(&self) -> Epoch {
        let mut s = self.state.lock().await;
        s.epoch += 1;
        s.pending = None;
        s.deadline = None;
        s.phase = Phase::Idle;
        s.epoch
    }

    /// Snapshot of the current phase. Diagnostic / test seam.
    pub async fn phase(&self) -> Phase {
        self.state.lock().await.phase.clone()
    }

    /// Whether a no-wake follow-up window is currently open.
    pub async fn is_awaiting_follow_up(&self) -> bool {
        matches!(self.state.lock().await.phase, Phase::AwaitingFollowUp)
    }

    /// Snapshot of the outstanding clarification, if any.
    pub async fn pending(&self) -> Option<Clarification> {
        self.state.lock().await.pending.clone()
    }

    /// Atomically read the outstanding clarification IFF a follow-up window
    /// is LIVE — `phase == AwaitingFollowUp` AND `deadline` is in the future
    /// — returning the clarification and its deadline under ONE lock. This is
    /// the race-free gate for the `source=follow_up` branch: a separate
    /// `is_awaiting_follow_up()` + `deadline()` + `pending()` sequence has a
    /// TOCTOU window (a watchdog/barge-in can clear `pending` between the
    /// calls), so callers MUST use this instead. `None` ⇒ no live window
    /// (closed / expired / never opened) ⇒ handle the reply as ordinary.
    pub async fn live_follow_up(&self) -> Option<(Clarification, Instant)> {
        let s = self.state.lock().await;
        if !matches!(s.phase, Phase::AwaitingFollowUp) {
            return None;
        }
        match (s.pending.as_ref(), s.deadline) {
            (Some(c), Some(dl)) if dl > Instant::now() => Some((c.clone(), dl)),
            _ => None,
        }
    }

    /// Snapshot of the follow-up deadline, if a window is open.
    pub async fn deadline(&self) -> Option<Instant> {
        self.state.lock().await.deadline
    }

    /// The live per-turn epoch (latest minted). Used by the orchestrator
    /// Piper gate to decide whether a turn has been superseded.
    pub async fn epoch(&self) -> Epoch {
        self.state.lock().await.epoch
    }

    /// The live session id. Diagnostic (joined to spans).
    pub async fn session_id(&self) -> SessionId {
        self.state.lock().await.id
    }

    /// Record that the turn minted under `epoch` has begun resolving
    /// `utterance`. Sets `last_turn` to a `Resolving` echo so a near-immediate
    /// re-ask can coalesce with it rather than superseding and killing the
    /// in-flight answer (design Decisions 6 + 8).
    pub async fn begin_resolving(&self, utterance: &str, epoch: Epoch) {
        let mut s = self.state.lock().await;
        // If the prior turn is still marked `Resolving`, this new (different)
        // turn supersedes it — it either completed without us seeing it
        // (request cancelled / panicked between begin and mark) or was a
        // genuine supersede. Either way its answer is now superseded, so drop
        // any coalesce promotion keyed to it; this keeps `EPOCH_PROMOTIONS`
        // bounded (each abandoned entry is reclaimed by the next turn) and is
        // the correct supersede semantics (the old answer should be gated out,
        // not promoted).
        if let Some(prev) = s.last_turn.as_ref() {
            if matches!(prev.outcome, TurnOutcome::Resolving) {
                clear_epoch_promotion_for(prev.epoch);
            }
        }
        s.last_turn = Some(TurnEcho {
            utterance: normalize_utterance(utterance),
            outcome: TurnOutcome::Resolving,
            epoch,
            at: Instant::now(),
        });
    }

    /// Mark the in-flight turn's terminal `outcome` (Resolved/Failed) and
    /// clear any coalesce promotion keyed to it — its answer has now
    /// dispatched (or failed), so later captures must not coalesce into a
    /// finished turn.
    pub async fn mark_turn_outcome(&self, epoch: Epoch, outcome: TurnOutcome) {
        {
            let mut s = self.state.lock().await;
            if let Some(echo) = s.last_turn.as_mut() {
                if echo.epoch == epoch {
                    echo.outcome = outcome;
                }
            }
        }
        clear_epoch_promotion_for(epoch);
    }

    /// Coalesce test for a new capture (utterance `utterance`, minted under
    /// `new_epoch`). When the last turn is still `Resolving` and the new
    /// normalised utterance matches it, this is a re-ask of a still-computing
    /// turn: PROMOTE that turn's answer to `new_epoch` (so the satellite gate
    /// and the orchestrator Piper gate let it through despite the newer wake)
    /// and return `true` — the caller drops this capture instead of producing
    /// a second, overlapping response. Returns `false` to proceed as a normal
    /// (superseding) turn.
    pub async fn try_coalesce(&self, utterance: &str, new_epoch: Epoch) -> bool {
        let from_epoch = {
            let s = self.state.lock().await;
            match s.last_turn.as_ref() {
                Some(echo)
                    if matches!(echo.outcome, TurnOutcome::Resolving)
                        // Age bound: only coalesce into a turn that could
                        // plausibly still be computing. A `Resolving` echo
                        // older than this is an abandoned turn (request
                        // cancelled / panicked before it reached a terminal
                        // outcome) — coalescing into it would drop a real
                        // re-ask forever (echo-livelock), so treat it as dead.
                        && echo.at.elapsed() < COALESCE_MAX_AGE
                        && echo.utterance == normalize_utterance(utterance) =>
                {
                    Some(echo.epoch)
                }
                _ => None,
            }
        };
        match from_epoch {
            Some(from) => {
                set_epoch_promotion(from, new_epoch);
                true
            }
            None => false,
        }
    }

    /// Mark the chime sink as ducked for this wake/listen turn. Called
    /// from `/listening/start`'s chime-active branch (no playback token
    /// minted in that branch — chime barge-in is a different state).
    pub async fn mark_chime_ducked(&self) {
        let mut s = self.state.lock().await;
        s.chime_ducked = true;
    }

    /// `/listening/cancel` path. Idempotent — token mismatch / already-
    /// ended window is a no-op. Also restores the chime sink if it was
    /// ducked.
    pub async fn cancel(self: &Arc<Self>, state: &Arc<ServerState>, token: Option<ListenToken>) {
        self.end_listen_inner(state, token).await;
        self.restore_chime_if_ducked().await;
    }

    /// `/listen` end-of-listen path. Same as `cancel` shape-wise; named
    /// distinctly so call sites read clearly.
    pub async fn complete(self: &Arc<Self>, state: &Arc<ServerState>, token: Option<ListenToken>) {
        self.end_listen_inner(state, token).await;
        self.restore_chime_if_ducked().await;
    }

    /// TTS-only end-of-listen (`say.rs`, `whatsapp_inbound.rs`). These
    /// paths have no preceding `/listening/start` in the common case;
    /// when no window is active this is a no-op. Does NOT restore the
    /// chime sink (TTS paths don't touch chime ducking).
    pub async fn end_listen_tts_only(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        token: Option<ListenToken>,
    ) {
        self.end_listen_inner(state, token).await;
    }

    /// Read-only view of the currently active token. For `/health` and
    /// diagnostics.
    pub async fn current(&self) -> Option<ListenToken> {
        self.state.lock().await.current
    }

    /// Snapshot of the intent state. For tests and `/health`.
    pub async fn intent(&self) -> PlaybackIntent {
        self.state.lock().await.intent
    }

    /// A successful play/resume dispatch transitions intent to `Playing`.
    /// Clears `UserStopped` if set. When called during a listen window
    /// (`ListenDucked`) it overwrites the duck, so `end_listen_inner`
    /// will see `Playing` and skip the resume (the new provider is what
    /// should be playing now).
    pub async fn note_provider_playing(&self, _provider: Provider) {
        let mut s = self.state.lock().await;
        s.intent = PlaybackIntent::Playing;
    }

    /// A successful stop/pause dispatch transitions intent to
    /// `UserStopped`.
    pub async fn note_user_stopped(&self) {
        let mut s = self.state.lock().await;
        s.intent = PlaybackIntent::UserStopped;
    }

    /// End-of-listen common path. Atomically claims-and-clears the
    /// active-window token (invariant 3). On `ListenDucked { token: t }`
    /// where `t` matches the claimed token, runs `attempt_implicit_unpause`
    /// and CAS-transitions to `Playing` (CAS so a fresh `/listening/start`
    /// that re-ducked during the resume HTTP call keeps its own
    /// `ListenDucked`). Other states are no-ops.
    ///
    /// Concurrency note (preserved verbatim from `ListenWindow`): the lock
    /// is taken three times across a non-atomic sequence (claim/clear →
    /// read `owes_resume` → CAS after `attempt_implicit_unpause`). A fresh
    /// `start()` interleaving between the first two acquisitions can make
    /// `owes_resume` observe the *new* duck and fire one unnecessary resume
    /// HTTP call — but the final-state CAS is safe because the new duck's
    /// token won't match `claimed_token`, so `Playing` is never written for
    /// a window this call didn't own. The token CAS, not lock atomicity, is
    /// the safety mechanism (invariants 3–4).
    async fn end_listen_inner(&self, state: &Arc<ServerState>, token: Option<ListenToken>) {
        // safety: token CAS — see module doc (invariant 3).
        let claimed_token = {
            let mut s = self.state.lock().await;
            let active = match (s.current, token) {
                (Some(c), Some(t)) => c == t,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if !active {
                return;
            }
            let claimed = s.current;
            s.current = None;
            // Backstop: a follow-up window is held open under the listen
            // token that opened it (the success path skips `complete` so the
            // duck stays held across the prompt + reply — see
            // `http/listen.rs`). When that token's window ends for ANY reason
            // (watchdog timeout, `/listening/cancel`, the resolved reply's
            // own `complete`), close the follow-up so a held duck can never
            // outlive its window. The short-deadline closer (Group 7.1) and
            // barge-in (`begin_turn`) are the primary closers; this is the
            // safety net. No-op on a normal turn (pending already `None`).
            s.pending = None;
            s.deadline = None;
            s.phase = Phase::Idle;
            claimed
        };

        let owes_resume = {
            let s = self.state.lock().await;
            matches!(s.intent, PlaybackIntent::ListenDucked { .. })
        };
        if !owes_resume {
            return;
        }

        crate::http::attempt_implicit_unpause(state).await;

        let mut s = self.state.lock().await;
        if let PlaybackIntent::ListenDucked { token: t, .. } = s.intent {
            if Some(t) == claimed_token {
                s.intent = PlaybackIntent::Playing;
            }
        }
    }

    async fn restore_chime_if_ducked(&self) {
        let was_ducked = {
            let mut s = self.state.lock().await;
            std::mem::replace(&mut s.chime_ducked, false)
        };
        if !was_ducked {
            return;
        }
        self.chime.restore_chime_sink_if_active().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    use crate::config::Config;

    fn test_config() -> Arc<Config> {
        Arc::new(Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:1".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:1".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 5,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: PathBuf::from("/tmp/radiobox-test-conversation.json"),
            satellite_url: "http://127.0.0.1:1".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: PathBuf::from("/tmp/radiobox-test-activations-conv"),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
            wake_phrase_strip_regex: String::new(),
            preferences_path: PathBuf::from("/tmp/radiobox-test-preferences-conv.json"),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: PathBuf::from("/tmp/radiobox-test-picker-weights-conv.json"),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: PathBuf::from("/tmp/radiobox-test-spotify-token-conv.json"),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 60_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        })
    }

    fn make_window() -> Arc<Conversation> {
        let cfg = test_config();
        // `with_base_url` defaults `dry_run: false`, so the satellite client
        // would attempt a real TCP connection if any method were called. The
        // dead-port URL (`http://127.0.0.1:1` from `test_config`) is only safe
        // because no test in this file calls a chime path that would in turn
        // POST to the satellite (every relevant test either keeps
        // `chime.is_active = false` so `restore_chime_sink_if_active` early-
        // returns, or never reaches the chime branches at all). A new test
        // that sets `is_active = true` and exercises restore/silence will
        // hang ~5s on connect-refused — point a real `with_base_url` at an
        // in-process stub server instead.
        let sat_client = Arc::new(
            crate::satellite_client::SatelliteClient::with_base_url(cfg.satellite_url.clone())
                .expect("build satellite client"),
        );
        let chime = Arc::new(ChimeCoordinator::new(cfg, sat_client));
        // Long watchdog so it never fires during these tests.
        Conversation::new(chime, 60_000)
    }

    /// Bare-bones state harness for tests that exercise the state
    /// machine without touching `attempt_implicit_unpause`. These tests
    /// stay in the `ListenDucked`-doesn't-fire-resume cases so they
    /// don't need a `ServerState`.
    async fn run_intent_test<F, Fut>(f: F)
    where
        F: FnOnce(Arc<Conversation>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        f(make_window()).await;
    }

    #[tokio::test]
    async fn token_is_monotonic() {
        // We can't call `start` without a `ServerState`; instead poke
        // ConversationState directly the way `start` would, and assert the
        // counter monotonicity property.
        let lw = make_window();
        {
            let mut s = lw.state.lock().await;
            s.counter += 1;
            s.current = Some(s.counter);
            assert_eq!(s.counter, 1);
        }
        {
            let mut s = lw.state.lock().await;
            s.current = None;
            s.counter += 1;
            s.current = Some(s.counter);
            assert_eq!(s.counter, 2);
        }
    }

    #[tokio::test]
    async fn complete_then_cancel_is_noop() {
        run_intent_test(|lw| async move {
            // Set up an active window in Idle (so end_listen_inner skips
            // the resume branch and stays purely in the state-machine).
            {
                let mut s = lw.state.lock().await;
                s.counter = 5;
                s.current = Some(5);
            }
            // Simulate `complete` clearing the window: the inner path
            // sees current=5, token=Some(5), claims and clears.
            {
                let mut s = lw.state.lock().await;
                assert_eq!(s.current, Some(5));
                s.current = None;
            }
            // Now `cancel(Some(5))` should be a no-op (current is None).
            {
                let s = lw.state.lock().await;
                let active = match (s.current, Some(5u64)) {
                    (Some(c), Some(t)) => c == t,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                assert!(!active, "second end-of-listen call must be a no-op");
                // Verify nothing changes.
                let before = s.current;
                drop(s);
                let s = lw.state.lock().await;
                assert_eq!(s.current, before);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn cancel_then_stale_watchdog_is_noop() {
        // Open token 1, cancel it (clear), then a stale watchdog firing
        // for token 1 should see current=None and skip.
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.counter = 1;
                s.current = Some(1);
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            // Cancel-equivalent: clear via the inner check.
            {
                let mut s = lw.state.lock().await;
                let active = matches!((s.current, Some(1u64)), (Some(c), Some(t)) if c == t);
                assert!(active);
                s.current = None;
            }
            // Stale watchdog fires for token 1 — current is None → no-op.
            {
                let s = lw.state.lock().await;
                let still_active = s.current == Some(1);
                assert!(!still_active);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn note_provider_playing_during_listen_overrides_resume_target() {
        // When a skill records a provider as playing during a listen
        // window (ListenDucked), end-of-listen sees Playing and skips
        // the implicit-unpause — the just-dispatched skill's playback
        // stands.
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.counter = 1;
                s.current = Some(1);
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            lw.note_provider_playing(Provider::Spotify).await;
            // owes_resume check now sees Playing, not ListenDucked.
            {
                let s = lw.state.lock().await;
                let owes_resume = matches!(s.intent, PlaybackIntent::ListenDucked { .. });
                assert!(!owes_resume, "note_provider_playing must override the duck");
                assert!(matches!(s.intent, PlaybackIntent::Playing));
            }
        })
        .await;
    }

    #[tokio::test]
    async fn note_user_stopped_during_listen_overrides_resume_target() {
        run_intent_test(|lw| async move {
            {
                let mut s = lw.state.lock().await;
                s.intent = PlaybackIntent::ListenDucked {
                    prior: PriorState {
                        provider: Provider::Bbc,
                    },
                    token: 1,
                };
            }
            lw.note_user_stopped().await;
            let s = lw.state.lock().await;
            assert!(matches!(s.intent, PlaybackIntent::UserStopped));
        })
        .await;
    }

    #[tokio::test]
    async fn restore_chime_if_ducked_clears_flag_even_when_not_active() {
        // Flag was set but the chime is not active (was silenced
        // mid-window). We must still clear the flag.
        let lw = make_window();
        lw.mark_chime_ducked().await;
        assert!(lw.state.lock().await.chime_ducked);
        // chime.is_active is false (we never fired).
        lw.restore_chime_if_ducked().await;
        assert!(!lw.state.lock().await.chime_ducked);
    }

    // Sanity check that the AtomicU64-replacement still gives unique
    // tokens under concurrent access (smoke-tests the mutex model).
    #[tokio::test]
    async fn concurrent_start_yields_unique_tokens() {
        let lw = make_window();
        let mut handles = Vec::new();
        for _ in 0..16 {
            let lw = lw.clone();
            handles.push(tokio::spawn(async move {
                let mut s = lw.state.lock().await;
                s.counter += 1;
                s.counter
            }));
        }
        let mut seen = std::collections::HashSet::new();
        for h in handles {
            let t = h.await.unwrap();
            assert!(seen.insert(t), "duplicate token: {t}");
        }
        assert_eq!(seen.len(), 16);
        // Final counter equals number of mints. (Counter monotonicity is
        // now mutex-serialised, not `AtomicU64`-ordered — this smoke-tests
        // the mutex model.)
        assert_eq!(lw.state.lock().await.counter, 16);
    }

    /// Construction guard: a freshly constructed conversation has the
    /// conversational fields inert (`pending == None`, `phase == Idle`,
    /// epoch/session unminted). The follow-up window is only reached after
    /// a skill opts in via `open_follow_up`; on construction it is closed.
    #[tokio::test]
    async fn conversational_fields_are_inert_on_construction() {
        let conv = make_window();
        let s = conv.state.lock().await;
        assert!(s.pending.is_none(), "pending must be None on construction");
        assert!(matches!(s.phase, Phase::Idle), "phase must start Idle");
        assert!(
            !matches!(s.phase, Phase::AwaitingFollowUp),
            "AwaitingFollowUp must not be reached without open_follow_up"
        );
        assert_eq!(s.epoch, 0, "epoch is dormant (0) until the epoch group");
        assert_eq!(s.id, SessionId(0), "session id is dormant (0) until minted");
        assert!(
            s.last_turn.is_none(),
            "last_turn is wired in the coalesce group"
        );
    }

    fn test_clarification() -> Clarification {
        Clarification {
            skill: "bbc".to_string(),
            kind: ClarificationKind::WhichStation,
            candidates: vec![
                Candidate {
                    id: "radio4".to_string(),
                    label: "Radio 4".to_string(),
                },
                Candidate {
                    id: "radio6".to_string(),
                    label: "Radio 6 Music".to_string(),
                },
            ],
            original_query: "the archers omnibus".to_string(),
            prompt_spoken: "I didn't find that — which station?".to_string(),
            rounds_used: 0,
            on_dismiss: None,
        }
    }

    /// Group 8.1 — the single setup point every routing/state test reuses.
    /// Places a `Conversation` in `AwaitingFollowUp` with a caller-specified
    /// `pending`, at a chosen `epoch`/`session` (minted by replaying
    /// `begin_turn`), and a `deadline` (live or already-expired). Returns the
    /// conversation ready for a follow-up reply.
    async fn make_window_awaiting_followup(
        pending: Clarification,
        epoch: u64,
        deadline: Instant,
    ) -> Arc<Conversation> {
        let conv = make_window();
        // Mint a session by replaying begin_turn so epoch == session == epoch.
        for _ in 0..epoch {
            conv.begin_turn().await;
        }
        let opened = conv.open_follow_up(pending, deadline, epoch).await;
        assert!(
            opened,
            "builder should open the window (epoch matches live)"
        );
        conv
    }

    #[tokio::test]
    async fn builder_places_conversation_in_awaiting_follow_up() {
        let live = Instant::now() + Duration::from_secs(30);
        let conv = make_window_awaiting_followup(test_clarification(), 3, live).await;
        assert!(conv.is_awaiting_follow_up().await);
        assert_eq!(conv.epoch().await, 3);
        assert_eq!(conv.session_id().await, SessionId(3));
        let pending = conv.pending().await.expect("pending populated");
        assert_eq!(pending.kind, ClarificationKind::WhichStation);
        assert_eq!(pending.candidates.len(), 2);
    }

    #[tokio::test]
    async fn builder_supports_an_expired_deadline() {
        // 10.2: an already-expired deadline — the window is open in state but
        // the executor will treat it as window-closed.
        let expired = Instant::now() - Duration::from_secs(1);
        let conv = make_window_awaiting_followup(test_clarification(), 2, expired).await;
        let dl = conv.deadline().await.expect("deadline set");
        assert!(dl < Instant::now(), "deadline is in the past");
    }

    #[tokio::test]
    async fn expired_window_with_a_dismiss_fallback_is_not_live() {
        // 4.6 / spec "Deadline expiry ignores the fallback": expiry is the
        // window-timer path — `live_follow_up` is the ONLY gate into
        // follow-up resolution, and it returns None on an expired deadline
        // without ever consulting `on_dismiss`, so the fallback cannot run.
        let mut c = test_clarification();
        c.on_dismiss = Some(radiobox_voice::skill::DismissFallback::RunCandidate {
            candidate: Candidate {
                id: "latest".into(),
                label: "Latest episode".into(),
            },
        });
        let expired = Instant::now() - Duration::from_secs(1);
        let conv = make_window_awaiting_followup(c, 2, expired).await;
        assert!(
            conv.live_follow_up().await.is_none(),
            "an expired window is not live, fallback or not"
        );
    }

    #[tokio::test]
    async fn open_follow_up_sets_pending_and_phase_together() {
        let conv = make_window();
        assert!(!conv.is_awaiting_follow_up().await);
        let deadline = Instant::now() + Duration::from_secs(30);
        assert!(
            conv.open_follow_up(test_clarification(), deadline, 0).await,
            "unstamped epoch opens unconditionally"
        );

        // pending == Some ⇔ phase == AwaitingFollowUp
        let s = conv.state.lock().await;
        assert!(s.pending.is_some(), "pending populated");
        assert!(
            matches!(s.phase, Phase::AwaitingFollowUp),
            "phase reaches AwaitingFollowUp"
        );
        assert!(s.deadline.is_some(), "deadline armed");
        assert_eq!(s.pending.as_ref().unwrap().skill, "bbc");
    }

    #[tokio::test]
    async fn open_follow_up_dropped_when_epoch_superseded() {
        // A barge-in advanced the live epoch while this turn was resolving;
        // the superseded turn must not re-open a window on the new session.
        let conv = make_window();
        let my_epoch = conv.begin_turn().await; // live epoch = my_epoch
        let _bargein = conv.begin_turn().await; // live epoch now my_epoch+1
        let deadline = Instant::now() + Duration::from_secs(30);
        let opened = conv
            .open_follow_up(test_clarification(), deadline, my_epoch)
            .await;
        assert!(!opened, "stale-epoch open is dropped");
        assert!(!conv.is_awaiting_follow_up().await, "no window opened");
        assert!(conv.pending().await.is_none());
    }

    #[tokio::test]
    async fn close_follow_up_clears_pending_and_phase_atomically() {
        let conv = make_window();
        let deadline = Instant::now() + Duration::from_secs(30);
        conv.open_follow_up(test_clarification(), deadline, 0).await;
        assert!(conv.is_awaiting_follow_up().await);

        conv.close_follow_up().await;
        let s = conv.state.lock().await;
        assert!(s.pending.is_none(), "pending cleared");
        assert!(matches!(s.phase, Phase::Idle), "phase back to Idle");
        assert!(s.deadline.is_none(), "deadline cleared");
    }

    #[tokio::test]
    async fn close_follow_up_is_idempotent() {
        let conv = make_window();
        conv.close_follow_up().await; // already closed — no panic, no change
        assert!(!conv.is_awaiting_follow_up().await);
        assert!(conv.pending().await.is_none());
    }

    #[tokio::test]
    async fn superseding_wake_clears_open_follow_up() {
        // Barge-in: a fresh wake (begin_turn) over an outstanding question
        // abandons the follow-up — new conversation wins.
        let conv = make_window();
        let deadline = Instant::now() + Duration::from_secs(30);
        conv.open_follow_up(test_clarification(), deadline, 0).await;
        let before = conv.session_id().await;

        let new_epoch = conv.begin_turn().await;

        assert!(
            !conv.is_awaiting_follow_up().await,
            "barge-in clears the follow-up phase"
        );
        assert!(conv.pending().await.is_none(), "barge-in clears pending");
        assert!(conv.deadline().await.is_none(), "barge-in clears deadline");
        let after = conv.session_id().await;
        assert_ne!(before, after, "begin_turn mints a NEW session (barge-in)");
        assert_eq!(new_epoch, conv.epoch().await);
    }

    #[tokio::test]
    async fn follow_up_turn_bumps_epoch_same_session_and_closes_window() {
        // class-2/class-3 resolution: run as a new turn in the SAME
        // conversation (epoch++, session unchanged), window closed.
        let conv = make_window();
        let base_epoch = conv.begin_turn().await; // mint a session
        let session = conv.session_id().await;
        conv.open_follow_up(
            test_clarification(),
            Instant::now() + Duration::from_secs(30),
            base_epoch,
        )
        .await;

        let new_epoch = conv.begin_follow_up_turn().await;

        assert_eq!(new_epoch, base_epoch + 1, "epoch bumped");
        assert_eq!(conv.session_id().await, session, "SAME session preserved");
        assert!(!conv.is_awaiting_follow_up().await, "window closed");
        assert!(conv.pending().await.is_none());
    }

    // ---- Coalesce guard (Group 5). Each test uses a UNIQUE epoch band so the
    // process-global `EPOCH_PROMOTIONS` map can't collide across parallel
    // tests. (Other tests in this binary that read `current_turn_epoch` —
    // e.g. the satellite_client play_canned tests at epochs 1/7 — never WRITE
    // a promotion, so the isolation only needs distinct WRITE keys here.) ----

    #[tokio::test]
    async fn failed_turn_also_clears_promotion() {
        let conv = make_window();
        conv.begin_resolving("set a timer", 161).await;
        assert!(conv.try_coalesce("set a timer", 162).await);
        // Promotion 161 -> 162 is live.
        let promoted = with_turn_epoch(async {
            set_turn_epoch(161);
            current_turn_epoch()
        })
        .await;
        assert_eq!(promoted, 162);
        // A FAILED outcome must clear the promotion just like Resolved (the
        // cleanup must not branch on the outcome variant).
        conv.mark_turn_outcome(161, TurnOutcome::Failed).await;
        let after = with_turn_epoch(async {
            set_turn_epoch(161);
            current_turn_epoch()
        })
        .await;
        assert_eq!(after, 161, "Failed turn clears the promotion too");
    }

    #[tokio::test]
    async fn superseding_turn_prunes_abandoned_promotion() {
        // A coalesce sets promotion {171 -> 172}. If turn 171 is then
        // superseded by a different-utterance turn (begin_resolving for a new
        // turn overwriting the Resolving echo), the abandoned 171 promotion is
        // pruned so the map stays bounded.
        let conv = make_window();
        conv.begin_resolving("play radio four", 171).await;
        assert!(conv.try_coalesce("play radio four", 172).await);
        // A different utterance now supersedes turn 171.
        conv.begin_resolving("what's the weather", 173).await;
        let remapped = with_turn_epoch(async {
            set_turn_epoch(171);
            current_turn_epoch()
        })
        .await;
        assert_eq!(remapped, 171, "the superseded turn's promotion is pruned");
    }

    #[tokio::test]
    async fn try_coalesce_false_with_no_prior_turn() {
        let conv = make_window();
        assert!(
            !conv.try_coalesce("play radio four", 110).await,
            "a fresh conversation has nothing to coalesce into"
        );
    }

    #[tokio::test]
    async fn re_ask_of_resolving_turn_coalesces_and_promotes_epoch() {
        let conv = make_window();
        // Turn A (epoch 121) begins resolving.
        conv.begin_resolving("play radio four", 121).await;
        // A re-ask (epoch 122) with the same utterance coalesces.
        assert!(
            conv.try_coalesce("play radio four", 122).await,
            "a re-ask of a still-resolving turn must coalesce"
        );
        // Turn A's answer, dispatched under its own task-local epoch 121, is
        // transparently promoted to 122 so the gates let it through.
        let promoted = with_turn_epoch(async {
            set_turn_epoch(121);
            current_turn_epoch()
        })
        .await;
        assert_eq!(
            promoted, 122,
            "the in-flight answer is promoted to the re-ask epoch"
        );

        // Once turn A resolves, the promotion is cleared.
        conv.mark_turn_outcome(121, TurnOutcome::Resolved).await;
        let after = with_turn_epoch(async {
            set_turn_epoch(121);
            current_turn_epoch()
        })
        .await;
        assert_eq!(after, 121, "promotion is cleared when the turn finishes");
    }

    #[tokio::test]
    async fn different_utterance_does_not_coalesce() {
        let conv = make_window();
        conv.begin_resolving("play radio four", 131).await;
        assert!(
            !conv.try_coalesce("what time is it", 132).await,
            "a different utterance supersedes rather than coalescing"
        );
    }

    #[tokio::test]
    async fn finished_turn_does_not_coalesce() {
        let conv = make_window();
        conv.begin_resolving("play radio four", 141).await;
        conv.mark_turn_outcome(141, TurnOutcome::Resolved).await;
        assert!(
            !conv.try_coalesce("play radio four", 142).await,
            "a re-ask after the turn already answered must NOT coalesce"
        );
    }

    #[tokio::test]
    async fn coalesce_matching_is_normalised() {
        let conv = make_window();
        conv.begin_resolving("Play  Radio   Four", 151).await;
        assert!(
            conv.try_coalesce("play radio four", 152).await,
            "case + whitespace differences must still coalesce (normalised match)"
        );
    }
}
