# Orchestrator: consolidate the listen window into one module

Status: needs-triage
Reported: 2026-05-21
Reporter: mazda (via improve-codebase-architecture review)

## What's there now

A single wake → listen → resume sequence is coordinated through five
pieces of state owned by four modules and four `ServerState` fields:

- `playback_intent: RwLock<PlaybackIntent>` — state machine for "what
  should we do at end-of-listen?" (`src/playback_intent.rs`).
- `current_listen_token: RwLock<Option<u64>>` + `listen_token_counter:
  AtomicU64` — window identity, used to make `end_listen` idempotent
  and to ignore stale watchdog firings (`src/server.rs:67-72`).
- `chime: Arc<ChimeCoordinator>` with `ducked_for_listen` flag —
  whether we attenuated audio during this listen (`src/chime.rs:40-90`).
- `last_playback: RwLock<NowPlayingState>` — cache for resume lookup.

These are touched from at least six entry points: `/listening/start`,
`/listening/cancel`, `/listen` end-of-listen, the watchdog timeout
task, chime fire, and TTS dispatch. The invariants live in
`openspec/changes/playback-intent-state-machine/design.md` (D1–D5),
not in any one module's interface.

## Why this is friction

- A contributor debugging a chime-duck-vs-early-resolution race walks
  five files.
- The atomic-token-claim safety proof is implicit in the code — no
  module owns it.
- The watchdog task spawn is fire-and-forget with no cancel handle;
  correctness comes from the token compare-and-swap, but that's not
  obvious from the call sites.

## Proposed shape

One module — call it `listen_window` — whose interface is roughly:

- `start(reason) -> ListenToken`
- `cancel(token)`
- `complete(token, outcome)` — applies `playback_intent`'s transition
  and triggers any resume.
- `current() -> Option<ListenToken>`

Internally it owns the token counter, intent state machine, chime
duck handle, and the watchdog task. `ServerState` holds one
`Arc<ListenWindow>` instead of four fields.

## Why not now / what to settle first

- Probably best done after any in-flight changes to the listen
  state machine land — touching this module while another change is
  open is high-conflict.
- Decide whether the watchdog task gets a cancel handle (and pays
  the complexity) or stays fire-and-forget (and the module just
  documents the token compare-and-swap as the safety mechanism).

## Tests that should survive the refactor

- `chime::tests::restore_after_listen_*` orchestrator unit tests.
- Any `playback_intent` state-machine tests in `playback_intent.rs`.
- The `/listening/cancel` idempotency tests in `http/listening.rs`.

## Related

- `openspec/changes/playback-intent-state-machine/` (archived)
- `.scratch/wake-loop-four-dispatch-paths-refactor/` (satellite-side
  sibling — both will simplify post-AEC)
