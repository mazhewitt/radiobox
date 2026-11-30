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
//!    The watchdog measures abandonment from the **last sign of life**,
//!    not from `/listening/start`: on each wake-up it re-reads the state
//!    under the lock and, while the token is still current, DEFERS
//!    (sleeps again, bounded) when a `/listen` turn is still `Resolving`
//!    (echo younger than `COALESCE_MAX_AGE`) or a follow-up window is
//!    live under this token (`deadline` in the future — it waits until
//!    the deadline + `WATCHDOG_WINDOW_GRACE`). It fires only when neither
//!    holds. Deferral is a loop over the same token CAS, so a slow list
//!    turn cannot self-abandon the window it opens after `watchdog_ms`,
//!    and no cancellation plumbing is needed. See `watchdog_verdict`.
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

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PriorState {
        pub provider: Provider,
    }
}

pub use intent::{PlaybackIntent, PriorState};

/// The sources a wake pause was issued to, recorded for the listen window so
/// its end resumes exactly those (audio-duck-on-wake, two sources).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PausedSources {
    pub bbc: bool,
    pub spotify: bool,
}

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

/// Grace the listen watchdog allows past a live follow-up window's deadline
/// before treating the window as abandoned. The satellite runs its own
/// window timer and POSTs `/listening/cancel` on silent timeout, and the
/// short-deadline closer / barge-in close it too; the watchdog is only the
/// last-resort closer, so it waits long enough that the primary closers
/// normally land first. Kept short under `cfg(test)` so the unit tests
/// that prove the backstop stay fast.
#[cfg(not(test))]
const WATCHDOG_WINDOW_GRACE: Duration = Duration::from_secs(2);
#[cfg(test)]
const WATCHDOG_WINDOW_GRACE: Duration = Duration::from_millis(100);

/// Floor on a watchdog re-check interval so a `Resolving` echo at the very
/// edge of `COALESCE_MAX_AGE` can never spin the watchdog loop.
const WATCHDOG_MIN_RECHECK: Duration = Duration::from_millis(50);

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
    /// What the wake pauses of the current duck paused. `None` until
    /// `/listening/start` records it (end-of-listen then resumes the current
    /// provider, as before). Kept when a superseding wake re-keys the duck.
    paused: Option<PausedSources>,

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
            paused: None,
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

/// What the listen watchdog should do on one wake-up, given that the
/// listen token it was armed for is still `current`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatchdogVerdict {
    /// The token is no longer current — another end path closed the window.
    Stale,
    /// A follow-up window is live under this token: sleep until its
    /// deadline (+ grace) and look again.
    DeferForWindow(Duration),
    /// The `/listen` turn under this token is still `Resolving` (and its
    /// echo is young enough to be trusted): sleep a bounded interval and
    /// look again.
    DeferForResolving(Duration),
    /// No sign of life: end the listen window.
    Fire,
}

/// Pure decision for the listen watchdog: abandonment is measured from the
/// LAST SIGN OF LIFE, not from `/listening/start`. A live follow-up window
/// (`deadline` in the future) defers to that deadline + [`WATCHDOG_WINDOW_GRACE`];
/// a `/listen` turn still `Resolving` (echo younger than [`COALESCE_MAX_AGE`])
/// defers by at most one watchdog period. Total deferral is bounded by
/// construction: a `Resolving` echo is trusted for at most `COALESCE_MAX_AGE`,
/// a window is trusted until its own deadline (+ grace), and a discarded
/// follow-up capture keeps the SAME deadline, so there is no unbounded
/// chaining. Caller has already checked that the token is current.
fn watchdog_verdict(s: &ConversationState, watchdog_ms: u64, now: Instant) -> WatchdogVerdict {
    if let Some(d) = s.deadline {
        if d > now {
            return WatchdogVerdict::DeferForWindow((d - now) + WATCHDOG_WINDOW_GRACE);
        }
    }
    if let Some(echo) = s.last_turn.as_ref() {
        if echo.outcome == TurnOutcome::Resolving {
            let age = now.saturating_duration_since(echo.at);
            if age < COALESCE_MAX_AGE {
                let remaining = COALESCE_MAX_AGE - age;
                let wait = remaining
                    .min(Duration::from_millis(watchdog_ms))
                    .max(WATCHDOG_MIN_RECHECK);
                return WatchdogVerdict::DeferForResolving(wait);
            }
        }
    }
    WatchdogVerdict::Fire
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
    ///
    /// The watchdog first wakes after `watchdog_ms`. If the token is still
    /// current it consults [`watchdog_verdict`]: a `/listen` turn still
    /// `Resolving` or a live follow-up window under this token is a sign
    /// of life and defers the reap (bounded — by `COALESCE_MAX_AGE` for a
    /// resolving turn, by the window's own deadline + grace for a window);
    /// only with no sign of life does it end the listen. It therefore
    /// still backstops a satellite that never POSTs `/listening/cancel`
    /// and the after-boop reprompt path, without counting a slow turn's
    /// own LLM + TTS time against the follow-up window it opens.
    pub async fn start(self: &Arc<Self>, state: &Arc<ServerState>) -> ListenToken {
        let provider = state.playback.current_provider().await;
        let token = {
            let mut s = self.state.lock().await;
            s.counter += 1;
            let token = s.counter;
            s.current = Some(token);
            match s.intent {
                PlaybackIntent::Playing => {
                    s.intent = PlaybackIntent::ListenDucked {
                        prior: PriorState { provider },
                        token,
                    };
                    s.paused = None;
                }
                // A superseding wake inherits the owed resume: re-key the
                // duck to the new window (keeping `prior`) so its
                // end-of-listen CAS writes `Playing`. The stale token's
                // closes bail on `current` (invariants 3–4).
                PlaybackIntent::ListenDucked { prior, .. } => {
                    s.intent = PlaybackIntent::ListenDucked { prior, token };
                }
                _ => {}
            }
            token
        };

        let me = self.clone();
        let state_for_watchdog = state.clone();
        let watchdog_ms = self.watchdog_ms;
        tokio::spawn(async move {
            let mut next_wait = Duration::from_millis(watchdog_ms);
            let mut deferrals_window: u32 = 0;
            let mut deferrals_resolving: u32 = 0;
            loop {
                tokio::time::sleep(next_wait).await;
                // safety: token CAS — see module doc (invariant 4). If
                // `complete` or `cancel` ran first, `current` no longer
                // matches and `end_listen_inner` is a no-op.
                let verdict = {
                    let s = me.state.lock().await;
                    if s.current != Some(token) {
                        WatchdogVerdict::Stale
                    } else {
                        watchdog_verdict(&s, watchdog_ms, Instant::now())
                    }
                };
                match verdict {
                    WatchdogVerdict::Stale => {
                        tracing::debug!(
                            token,
                            "listen_watchdog_stale; another end path already closed the window"
                        );
                        return;
                    }
                    WatchdogVerdict::DeferForWindow(wait) => {
                        deferrals_window += 1;
                        tracing::debug!(
                            token,
                            wait_ms = wait.as_millis() as u64,
                            "listen_watchdog_deferred; follow-up window live under this token"
                        );
                        next_wait = wait;
                    }
                    WatchdogVerdict::DeferForResolving(wait) => {
                        deferrals_resolving += 1;
                        tracing::debug!(
                            token,
                            wait_ms = wait.as_millis() as u64,
                            "listen_watchdog_deferred; /listen turn still resolving"
                        );
                        next_wait = wait;
                    }
                    WatchdogVerdict::Fire => {
                        tracing::warn!(
                            token,
                            watchdog_ms,
                            deferrals_window,
                            deferrals_resolving,
                            "listen_watchdog_fired; treating listen window as abandoned"
                        );
                        me.end_listen_inner(&state_for_watchdog, Some(token)).await;
                        return;
                    }
                }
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
            clarification.kind.is_open()
                || clarification.kind == ClarificationKind::Continuation
                || clarification.kind == ClarificationKind::ShoppingItem
                || !clarification.candidates.is_empty(),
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

    /// Record the sources `/listening/start` is pausing for window `token`,
    /// merged with any a superseded window's duck already owes. No-op once
    /// the window has ended or a newer one has begun.
    pub async fn note_wake_pauses(&self, token: ListenToken, paused: PausedSources) {
        let mut s = self.state.lock().await;
        if s.current == Some(token) {
            let had = s.paused.unwrap_or_default();
            s.paused = Some(PausedSources {
                bbc: had.bbc || paused.bbc,
                spotify: had.spotify || paused.spotify,
            });
        }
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

    /// A successful voice seek claims `Playing` for the turn that dispatched
    /// it, as `note_provider_playing` does, unless a barge-in superseded that
    /// turn: a newer wake has begun its own turn (and paused playback for its
    /// capture), so the seek must not resume over it. The newer window owes
    /// the resume and sends it when it ends. Epoch-gated like
    /// `open_follow_up`: `turn_epoch == 0` (unstamped) is never gated.
    /// Returns `true` iff `Playing` was recorded, i.e. the caller may resume.
    pub async fn note_seek_playing(&self, _provider: Provider, turn_epoch: Epoch) -> bool {
        let mut s = self.state.lock().await;
        if turn_epoch != 0 && s.epoch != turn_epoch {
            return false;
        }
        s.intent = PlaybackIntent::Playing;
        true
    }

    /// A successful stop/pause dispatch transitions intent to
    /// `UserStopped`.
    pub async fn note_user_stopped(&self) {
        let mut s = self.state.lock().await;
        s.intent = PlaybackIntent::UserStopped;
    }

    /// Playback is known to have stopped without a user command (the
    /// post-driftwatch auto-resume gave up): clear intent to `Idle` and
    /// `current_provider` back to its boot value (`Bbc`), the same end state
    /// as nothing playing, so the next wake neither pauses nor resumes the
    /// dead Spotify session.
    ///
    /// Compare-and-set: clears only while `current_provider` is still
    /// Spotify AND the intent is still `expected` (the value the resume
    /// started from). A user action in the meantime that changed either (a
    /// BBC play, a voice stop, a wake that ducked) is newer than the stale
    /// state and is left alone. Returns whether the state was cleared.
    pub async fn note_playback_lost(
        &self,
        state: &Arc<ServerState>,
        expected: PlaybackIntent,
    ) -> bool {
        // Lock order: provider, then conversation state. `start()` reads the
        // provider before taking the state lock and never holds both.
        let mut provider = state.playback.lock_provider_for_update().await;
        let mut s = self.state.lock().await;
        if *provider != Provider::Spotify || s.intent != expected {
            return false;
        }
        s.intent = PlaybackIntent::Idle;
        *provider = Provider::Bbc;
        true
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

        let paused = {
            let s = self.state.lock().await;
            if !matches!(s.intent, PlaybackIntent::ListenDucked { .. }) {
                return;
            }
            s.paused
        };

        match paused {
            Some(paused) => crate::http::resume_paused_sources(state, paused).await,
            None => crate::http::attempt_implicit_unpause(state).await,
        }

        let mut s = self.state.lock().await;
        if let PlaybackIntent::ListenDucked { token: t, .. } = s.intent {
            if Some(t) == claimed_token {
                s.intent = PlaybackIntent::Playing;
            }
        }
    }

    /// Restore the chime sink if this turn ducked it, then release the
    /// chime fire-queue hold taken at `/listening/start` (after the
    /// resolved command ran, so a "stop" has already silenced the held
    /// ring). The release is unconditional: a no-op when nothing is held.
    async fn restore_chime_if_ducked(&self) {
        let was_ducked = {
            let mut s = self.state.lock().await;
            std::mem::replace(&mut s.chime_ducked, false)
        };
        if was_ducked {
            self.chime.restore_chime_sink_if_active().await;
        }
        self.chime.release_listen_hold();
    }
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
