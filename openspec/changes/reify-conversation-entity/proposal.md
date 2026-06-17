## Why

A slow turn plus an impatient retry currently produces overlapping requests and overlapping spoken responses: the user says "hey jarvis set a timer for 30 seconds", ASR mishears it, the slow LLM fallthrough runs, the user re-asks into a mic that is still buffering, and when both turns finally speak they collide on the speaker. The root cause is that **no actor owns "which turn is live"** — a turn exists only as transient satellite decisions (`turn_policy.py`), a duck/resume token (`ListenWindow`), and a write-only trace label (`turn_id`). This change reifies the conversation as a first-class entity so liveness becomes a state lookup instead of a race. It is Phase 2 reliability work and the foundation the family's conversational follow-up feature (a later change) builds on.

## What Changes

- Introduce a `Conversation` entity on the orchestrator (single `Mutex<Conversation>` slot) that **absorbs** the existing `ListenWindow` so liveness + duck/resume share one lock domain instead of hand-rolled per-facet consensus.
- Land the **full struct shape** but keep the conversational fields **dormant** (`pending` always `None`, `phase` never reaches `AwaitingFollowUp`) — the follow-up behavior is a separate, gated change.
- Add a **per-turn epoch**, monotonic, bumped at wake-detect — the single scalar the satellite mirrors to decide override/liveness.
- **Satellite epoch-gate**: drop any `/play-canned` / `/speak` whose epoch is stale, and kill already-playing audio on supersede (generalize today's `_chime_process` handle-tracking to all playback).
- **Capture-queue flush** (and/or short cooldown) at end-of-dispatch so buffered retry audio can't replay as a ghost wake.
- **Coalesce guard**: a wake whose utterance matches an in-flight turn still resolving does not kill the good answer (prevents the self-cancelling echo livelock).
- Join `session_id` + `epoch` to `turn_id` on trace spans (per-conversation traces).

## Capabilities

### New Capabilities
<!-- None. The Conversation entity is an internal construct; it delivers no new user-facing capability on its own. The behavior change is a new requirement on an existing capability. -->

### Modified Capabilities
- `spoken-response`: NEW requirement — at most one turn's response reaches the speaker; a superseding wake drops the prior turn's in-flight response rather than letting both play.
- `wake-word-loop`: epoch stamp on each capture window; capture-queue flush (and/or cooldown) after dispatch so buffered audio is not replayed as a ghost wake.

## Impact

- **Targets**: Mac Studio orchestrator (Rust) + Raspberry Pi satellite (Python). VM untouched.
- **Orchestrator (Rust)**: new `Conversation` struct in `ServerState`; `ListenWindow` absorbed (`listen_window.rs` folded in, `listen_token` → `epoch`); `/listen` handler in `http/listen.rs` reads epoch for liveness.
- **Satellite (Python)**: `wakeword.py` stamps the epoch on capture, mirrors `active_epoch`, epoch-gates `/play-canned` & `/speak`, flushes the capture queue after dispatch, and extends handle-tracked kill-on-supersede to all playback.
- **Sequencing**: touches the same `run_loop` the dispatch-path refactor restructures — land this FIRST, then the refactor, then the follow-up change, to avoid rebasing onto a moved loop. Orchestrator half can start immediately.
- **No content-tier or VPN involvement.**
