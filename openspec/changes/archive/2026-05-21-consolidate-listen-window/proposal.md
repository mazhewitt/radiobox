## Why

One wake → listen → resume sequence is currently coordinated through five
pieces of state owned by four orchestrator modules and four `ServerState`
fields: `playback_intent`, `current_listen_token` + `listen_token_counter`,
`chime`/`ducked_for_listen`, and `last_playback`. These are touched from at
least six entry points (`/listening/start`, `/listening/cancel`, `/listen`
end-of-listen, the watchdog task, chime fire, TTS dispatch). The invariants
that bind them — atomic token claim, "duck iff we will restore", watchdog
keyed by token — live in the archived `playback-intent-state-machine`
design doc, not in any one module's interface. A contributor debugging a
chime-duck-vs-early-resolution race walks five files; the safety proof for
the stale-watchdog case is implicit.

This is hygiene work during Phase 3: a single owning module reduces the
surface a future change has to touch (e.g. when AEC obviates ducking, or
when the listen window grows additional outcomes).

## What Changes

- Introduce a new `listen_window` module in the orchestrator crate that owns
  the token counter, `PlaybackIntent` state machine, chime duck handle, and
  watchdog task.
- Expose a small interface: `start(reason) -> ListenToken`, `cancel(token)`,
  `complete(token, outcome)`, `current() -> Option<ListenToken>`.
- Collapse the four `ServerState` fields (`playback_intent`,
  `current_listen_token`, `listen_token_counter`, `ducked_for_listen` on
  `chime`) into a single `Arc<ListenWindow>` held by `ServerState`.
  `last_playback` remains separate — it is a resume cache, not part of the
  window state.
- HTTP handlers (`/listening/start`, `/listening/cancel`, `/listen`), the
  chime fire callback, the watchdog task, and TTS dispatch call only the
  `listen_window` interface — they no longer reach into intent state or the
  token counter directly.
- All existing externally observable behaviour is preserved: token
  semantics, idempotency, stale-watchdog rejection, chime restore-or-silence,
  and end-of-listen single-fire.

This is an internal refactor — no HTTP contract changes, no satellite
changes, no new capabilities.

## Capabilities

### New Capabilities

None. This change adds no new user-facing capability.

### Modified Capabilities

None. No spec requirements change. The `audio-duck-on-wake` and
`wake-word-loop` specs continue to describe the externally observable
behaviour (token return, idempotency, stale-watchdog rejection, chime
restore semantics) — those requirements are preserved exactly by this
refactor and their existing scenarios are the regression contract.

## Impact

- **Code**: `crates/orchestrator/src/server.rs` (state shape), new
  `crates/orchestrator/src/listen_window.rs`, `crates/orchestrator/src/chime.rs`
  (the duck flag moves out), `crates/orchestrator/src/playback_intent.rs`
  (becomes a private helper of `listen_window`), HTTP handlers under
  `crates/orchestrator/src/http/listening.rs`, and TTS dispatch sites.
- **Tests**: the existing `chime::tests::restore_after_listen_*`,
  `playback_intent` state-machine tests, and `/listening/cancel` idempotency
  tests in `http/listening.rs` MUST continue to pass without modification of
  their assertions. Test setup may change to construct a `ListenWindow`
  instead of poking individual fields.
- **APIs / deployment / dependencies**: no change.
- **Open design question** (settled in `design.md`): whether the watchdog
  task gains a cancel handle, or stays fire-and-forget with the token CAS
  documented as the safety mechanism.
