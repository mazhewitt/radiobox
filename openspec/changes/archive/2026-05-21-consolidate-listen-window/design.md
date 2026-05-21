## Context

A single wake → listen → resume sequence in the orchestrator is currently
coordinated through state spread across four modules and four `ServerState`
fields:

- `ServerState.playback_intent: RwLock<PlaybackIntent>` — the end-of-listen
  decision (`Idle | Playing(Provider) | UserStopped | Listening{...}`),
  defined in `crates/radiobox-orchestrator/src/playback_intent.rs`.
- `ServerState.current_listen_token: RwLock<Option<u64>>` plus
  `ServerState.listen_token_counter: AtomicU64` — the window identity used
  to make end-of-listen idempotent and to ignore stale watchdog firings.
- `ChimeCoordinator.ducked_for_listen: Arc<AtomicBool>` — whether we
  attenuated audio for this listen and therefore owe a restore.
- `ServerState.last_playback: RwLock<NowPlayingState>` — a resume-lookup
  cache (not part of the window state machine).

Entry points touching some subset of those fields:

1. `crates/radiobox-orchestrator/src/http/listening.rs`
   (`POST /listening/start`, `POST /listening/cancel`) — mints the token,
   calls `chime.mark_ducked_for_listen()`, transitions the intent state
   machine, spawns the watchdog.
2. `crates/radiobox-orchestrator/src/http/listen.rs` (`POST /listen`
   end-of-listen) — calls `playback_intent::end_listen` and clears the
   token.
3. The watchdog task spawned from `/listening/start` — fires
   `playback_intent::end_listen` if the token still matches.
4. `crates/radiobox-orchestrator/src/chime.rs` (chime fire callback) —
   touches duck/restore state.
5. `crates/radiobox-orchestrator/src/http/say.rs` and
   `crates/radiobox-orchestrator/src/whatsapp_inbound.rs` — call
   `playback_intent::end_listen` when a TTS-only path closes a window.
6. Skill dispatch sites (`skills/bbc.rs`, `skills/spotify.rs`,
   `skills/playback_control/*.rs`, `skills/stop_everything.rs`) — call
   `playback_intent::enter_playing(provider)` /
   `playback_intent::enter_user_stopped()` to record what should happen at
   the *next* end-of-listen.

The invariants binding these together (atomic token claim, "duck iff we
will restore", watchdog keyed by token, end-of-listen single-fire) live in
the archived `openspec/changes/playback-intent-state-machine/design.md`
(decisions D1–D5). No single module owns or enforces them; the safety
proof is implicit across call sites.

The externally observable behaviour — token returned to satellite,
idempotency of `/listening/cancel`, stale-watchdog rejection, chime
restore-or-silence — is fixed by the `audio-duck-on-wake` and
`wake-word-loop` capability specs and MUST be preserved.

## Goals / Non-Goals

**Goals:**

- One module — `crates/radiobox-orchestrator/src/listen_window.rs` — owns
  the listen-window state machine: token mint, intent transitions, chime
  duck handle, and the watchdog task.
- `ServerState` carries one `Arc<ListenWindow>` in place of
  `playback_intent`, `current_listen_token`, `listen_token_counter`, and
  the `ducked_for_listen` flag's caller-facing surface.
- HTTP handlers and skill code call only the `ListenWindow` interface;
  none of them touch the token counter, intent enum, or chime duck flag
  directly.
- The existing `chime::tests::restore_after_listen_*`,
  `playback_intent` state-machine tests, and `/listening/cancel`
  idempotency tests pass without changes to their assertions.
- The spec scenarios in `audio-duck-on-wake` (cancel idempotency, stale
  watchdog, chime restore) and `wake-word-loop` (token round-trip)
  continue to hold.

**Non-Goals:**

- Changing any HTTP contract (request/response shapes, headers, status
  codes, idempotency semantics).
- Changing satellite behaviour or any cross-service protocol.
- Changing `last_playback` — it is a resume-lookup cache, not part of the
  window state machine, and stays on `ServerState`.
- Adding new listen-window outcomes, AEC integration, or any behaviour
  beyond what the current code does. This is a refactor.
- Renaming the `PlaybackIntent` enum or its variants. It may move file
  but its public shape is unchanged so existing tests still compile.

## Decisions

### D1: `ListenWindow` is a single struct holding all window state behind one lock domain

`ListenWindow` owns:

- the monotonic token counter (`AtomicU64`)
- the current token (`Option<u64>`) under the same `RwLock` as the intent
  state machine, so a `start → claim token → set intent::Listening`
  sequence is one critical section
- a clone of `Arc<ChimeCoordinator>` for issuing `mark_ducked_for_listen`
  and `restore_or_silence`
- a clone of the `SatelliteClient` for the chime-restore HTTP call (the
  chime coordinator already takes this, so `ListenWindow` only needs a
  reference path through `ChimeCoordinator::restore_or_silence`)

Public methods:

- `start(reason: ListenReason) -> ListenToken` — atomically mints the
  next token, transitions `intent::Idle|Playing|UserStopped →
  Listening{...}`, records whether ducking happened, spawns the watchdog.
- `cancel(token: Option<ListenToken>) -> CancelOutcome` — idempotent:
  no-op if the token doesn't match the current one, otherwise runs the
  end-of-listen path.
- `complete(token: Option<ListenToken>, outcome: CompleteOutcome)` —
  end-of-listen from `/listen`: clears the token, transitions out of
  `Listening{...}` to the resume target (or `Idle` if the resolved
  command set a new intent — see D3), and triggers chime restore.
- `current() -> Option<ListenToken>` — for read-only callers
  (`/health`, diagnostics).
- `note_provider_playing(Provider)` — replaces
  `playback_intent::enter_playing(provider)`. Sets `intent::Playing(p)`
  iff we are not currently in `Listening{...}` (skills calling this
  during a listen window are the resolved command for that window;
  `complete()` will read this and resume to the new provider).
- `note_user_stopped()` — replaces
  `playback_intent::enter_user_stopped()`.
- `end_listen_tts_only(token: Option<ListenToken>)` — for `say.rs` and
  `whatsapp_inbound.rs`: closes a window without a content resume, leaving
  intent at `Idle` or whatever the user's spoken command set it to. This
  is `complete(token, CompleteOutcome::TtsOnly)`.

The intent state machine (`PlaybackIntent` enum + transition function)
moves to be a `mod intent` submodule of `listen_window`. The enum itself
stays `pub` so existing `Provider`/`PlaybackIntent` types in tests don't
break compilation.

**Alternative considered**: keep `PlaybackIntent` as its own top-level
module and have `ListenWindow` delegate to it. Rejected because the
critical "mint token AND set Listening intent in one CAS" property is
exactly what we want one module to enforce; two modules with two locks
re-introduce the bug class we're refactoring away from.

### D2: Token lifecycle is `Mutex` over `(counter, current)`, not separate atomics

The current `AtomicU64` counter + `RwLock<Option<u64>>` current-token
arrangement only works because every `start` site reads-then-writes both
under a careful ordering. `ListenWindow` collapses this to a single
`Mutex<WindowState>` where `WindowState` holds `{ counter: u64,
current: Option<u64>, intent: PlaybackIntent, chime_ducked: bool }`.
All transitions are now atomic by construction.

**Alternative considered**: keep the `RwLock` for read-mostly access
(`current()`, `/health`). Rejected — the read load is tiny (handful of
calls per turn), and a uniform `Mutex` removes a class of ordering bugs.

### D3: Skill-set provider during a listen window updates the *next* state, not the current one

When a skill calls `note_provider_playing(Provider::Bbc)` while we are in
`Listening{...}` (because the user's command was "play radio 4"), we
should resume to BBC after the listen window closes, not switch to BBC
*before* the listen window's chime-restore decision runs.

Concretely: `note_provider_playing(p)` while `intent == Listening{...}`
sets a `pending_resume: Option<Provider>` field inside `WindowState`.
`complete()` reads it and transitions to `Playing(p)` if set, otherwise
falls back to the captured pre-listen intent (the existing
`Listening{prev_intent}` payload).

This is what the current code does implicitly — the skill writes
`intent::Playing(p)` directly, overwriting `Listening{prev_intent}`, and
the end-of-listen watchdog/handler then sees `Playing(p)` and skips
restore. Making it explicit in the type is the whole point of the
refactor.

**Alternative considered**: keep the implicit overwrite. Rejected
because it conflates "the next thing we'll do" with "the thing we're
currently doing" and that conflation is exactly what makes the current
code hard to read.

### D4: Watchdog stays fire-and-forget; the token CAS is the safety mechanism (documented)

This is the open question from the source issue. We pick fire-and-forget
because:

- The watchdog's job is to release a stuck window. If `complete()` or
  `cancel()` runs first and increments to the next token, the watchdog's
  `if state.current == Some(my_token) { ... end_listen ... }` check
  short-circuits cleanly. This is correct today and stays correct.
- Adding a `JoinHandle` + `AbortHandle` introduces lifetime questions
  (who drops the handle? what if start is called twice quickly?) for no
  observable benefit — the dead watchdog has nothing to do except wake
  up, see the token mismatch, and return.
- The compare-and-swap argument is now stated in one place
  (`listen_window.rs`'s module doc + `start()` doc comment) instead of
  being inferred across files.

**Alternative considered**: cancel handle on the watchdog. Rejected: no
observed bug it solves, adds complexity, and is easy to add later if a
need appears.

### D5: `ServerState` field shape

After the refactor, `ServerState` has:

```
pub listen_window: Arc<ListenWindow>,   // new
// removed: pub playback_intent: RwLock<PlaybackIntent>,
// removed: pub current_listen_token: RwLock<Option<u64>>,
// removed: pub listen_token_counter: AtomicU64,
pub chime: Arc<ChimeCoordinator>,        // unchanged shape; the
                                         // ducked_for_listen flag moves
                                         // into WindowState
pub last_playback: RwLock<NowPlayingState>,  // unchanged
```

`ChimeCoordinator` loses `mark_ducked_for_listen` /
`is_ducked_for_listen` from its public surface — those become internal
to `ListenWindow`. `ChimeCoordinator::restore_or_silence` stays public
because the listen-window logic calls it; the duck-state bookkeeping
just lives in `WindowState` now.

### D6: Skill call sites change shape but keep semantics

Skills currently call free functions:
`crate::playback_intent::enter_playing(&ctx.state, Provider::Bbc)`.
After the refactor they call: `ctx.state.listen_window.note_provider_playing(Provider::Bbc)`.
This is a mechanical rename across `skills/bbc.rs`, `skills/spotify.rs`,
`skills/playback_control/{mod,pause_resume_stop,restart,skip,back_to_live}.rs`,
and `skills/stop_everything.rs`. No behaviour change.

Likewise `playback_intent::end_listen(&state, token)` becomes
`state.listen_window.end_listen_tts_only(token)` in `http/say.rs` and
`whatsapp_inbound.rs`.

## Risks / Trade-offs

- **[Risk]** Moving the intent state machine and the token counter into
  the same lock domain could in principle reduce parallelism (read of
  `current()` now takes a mutex). **Mitigation**: `current()` is called
  on the order of once per turn; the lock is held for nanoseconds. Not
  a real concern at this throughput.
- **[Risk]** `PlaybackIntent` is a public type used by tests; moving it
  to `listen_window::intent` could break test imports. **Mitigation**:
  re-export at `crate::playback_intent::PlaybackIntent` so existing
  test imports keep working without changes — this is a one-line
  re-export, not a back-compat shim that lives indefinitely. Drop it
  once all tests migrate (in the same PR if cheap, otherwise a
  follow-up listed in tasks).
- **[Risk]** "Did we lose ducking when complete races cancel?" — exactly
  the bug class this refactor exists to make obvious. **Mitigation**:
  the `WindowState` mutex makes the race impossible — both calls
  serialise on the same lock and the second sees `current == None` and
  no-ops.
- **[Trade-off]** This change touches many call sites (~10 files
  outside the new module) but each touch is a mechanical rename. The
  diff will be large but reviewable. The alternative — leaving the
  state spread out — costs every future contributor a multi-file
  walk.
- **[Risk]** In-flight changes to the listen state machine would
  conflict heavily with this refactor. **Mitigation**: check
  `openspec/changes/` and `.scratch/` for active listen-window work
  before starting; this change should land cleanly or wait.

## Migration Plan

1. Land `listen_window.rs` alongside the existing modules (no callers
   yet). All existing tests still pass because nothing has migrated.
2. Migrate `http/listening.rs` (`/listening/start`, `/listening/cancel`)
   and the watchdog to call `ListenWindow`. The spec scenarios in
   `audio-duck-on-wake` are the gate.
3. Migrate `http/listen.rs` (`/listen` end-of-listen) and `http/say.rs`
   / `whatsapp_inbound.rs` (TTS-only end).
4. Migrate skill call sites (bulk rename of
   `playback_intent::enter_playing` →
   `listen_window.note_provider_playing` etc.).
5. Delete `playback_intent.rs`'s free-function surface and the four
   `ServerState` fields. Keep the `PlaybackIntent` enum re-export until
   all tests are migrated, then delete that too.
6. Run `make test-local` after each step; `make test-all` before merge.

**Rollback**: revert the PR. The change is local to the orchestrator
crate and has no on-wire impact.

## Open Questions

None — D4 settles the watchdog cancel-handle question (stay
fire-and-forget). If during implementation we discover a case where the
watchdog needs to be cancelled (e.g. shutdown ordering), we lift it into
a follow-up rather than expanding this refactor.
