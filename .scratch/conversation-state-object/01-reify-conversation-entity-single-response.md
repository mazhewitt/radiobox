# Change 1: reify the Conversation entity + single-response guarantee

Status: ready-for-human (triaged 2026-06-16) — sequence FIRST; not gated; touches the wake loop
Reported: 2026-06-16
Reporter: mazda (captured from an `/opsx:explore` session)

## Symptom (the bug this fixes)

ASR mishears "hey jarvis set a timer for 30 seconds" → no skill regex matches → the
slow LLM aggregator fallthrough runs. While it's running:

- `dispatch()` in `satellite/src/wakeword.py` is a **blocking** `requests.post`
  (30s timeout, `RADIOBOX_WAKE_TIMEOUT_S`) on the **same thread** as the wake
  detector — so the loop is deaf during the turn.
- The PortAudio callback keeps filling the capture queue (`maxsize=64`,
  drop-oldest). The user, hearing nothing, re-asks. That audio buffers.
- Turn 1 finally returns and speaks via a *separate* path (orchestrator →
  satellite `/play-canned` → fire-and-forget `aplay` thread, no global lock).
- The loop resumes, drains the buffered retry as a **ghost wake** → turn 2 →
  response 2. Responses 1 and 2 overlap on the speaker.

Root cause: **no actor owns "which turn is live."** The existing `listen_token` /
`ListenWindow` CAS machinery (~95 lines across `listen_window.rs`, `wakeword.py`,
`turn_policy.py`) guards only the duck/resume facet — it's hand-rolled consensus for
*one slice* of a turn that was never reified.

## What this change does

Reify the turn/session as the `Conversation` struct (see [DESIGN.md](DESIGN.md)) and
absorb `ListenWindow` into it so liveness + resume live in one lock domain. Land the
**full struct shape** but with the conversational fields **dormant** (`pending`
always `None`, `phase` never reaches `AwaitingFollowUp`).

Behaviour delivered:

1. **Per-turn epoch**, bumped at wake-detect — the monotonic override/liveness token.
2. **Satellite epoch-gate** — drop any `/play-canned` / `/speak` whose epoch is
   stale; kill already-playing audio on supersede (generalize the existing
   `_chime_process` / `_chime_lock` / auto-silence handle to all playback).
3. **Capture-queue flush** (and/or short cooldown) at end-of-dispatch so buffered
   retry audio can't replay as a ghost wake.
4. **Coalesce guard** — a wake whose utterance matches an in-flight turn that is
   still `Resolving` does not kill the good answer (prevents the
   self-cancelling echo livelock).
5. `session_id` + `epoch` join `turn_id` on spans (per-conversation traces).

## Scope boundary

- IN: the entity, `ListenWindow` absorption (pure refactor, no capability change),
  epoch + satellite epoch-gate + queue flush + coalesce guard.
- OUT: the no-wake follow-up window, `pending`/`Clarification`, the BBC
  clarify-on-failure UX — all of that is Change 2 (it activates the dormant fields).

## Why not gated

The satellite footprint here is *additive* and small (epoch stamp, epoch-gate,
queue flush) — it does not need the dispatch-path refactor or the XVF3800 AEC slice.
But it **touches the same `run_loop`** the refactor restructures, so land this FIRST,
then the refactor, then Change 2 — otherwise this rebases onto a moved loop. The
orchestrator half (the entity itself) can start immediately regardless.

## Spec deltas

- `spoken-response` — NEW requirement: at most one turn's response reaches the
  speaker; a superseding wake drops the prior turn's response.
- `wake-word-loop` — epoch stamp on capture; queue flush after dispatch.

## Open decisions (carry into the design step on promotion)

- Queue hygiene: hard flush vs short post-turn cooldown vs both.
- Coalesce equivalence: exact transcript match vs normalized/fuzzy.

## Comments

(none yet)
