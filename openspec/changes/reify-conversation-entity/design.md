## Context

Radiobox has no first-class object for "the conversation in progress." A turn exists only as (a) transient pure decisions on the satellite (`satellite/src/turn_policy.py`), (b) a token + intent enum on the orchestrator (`ListenWindow` in `crates/radiobox-orchestrator/src/listen_window.rs`), and (c) a write-only trace label (`turn_id`, stamped on spans but never *read to decide*). The duck/resume facet is the only slice that was ever reified, and it was reified as ~95 lines of hand-rolled consensus (monotonic `listen_token`, compare-and-swap on `current`, a fire-and-forget watchdog) spread across `listen_window.rs`, `wakeword.py`, and `turn_policy.py`.

The concrete failure this change fixes: ASR mishears "hey jarvis set a timer for 30 seconds" → no skill regex matches → the slow LLM fallthrough runs. While it runs, `dispatch()` in `satellite/src/wakeword.py` is a **blocking** `requests.post` (30 s timeout, `RADIOBOX_WAKE_TIMEOUT_S`) on the **same thread** as the wake detector, so the loop is deaf during the turn. The PortAudio callback keeps filling the capture queue (`maxsize=64`, drop-oldest). The user, hearing nothing, re-asks; that audio buffers. Turn 1 finally returns and speaks via a *separate* path (orchestrator → satellite `/play-canned` → fire-and-forget `aplay` thread, no global lock). The loop resumes, drains the buffered retry as a **ghost wake** → turn 2 → response 2. Responses 1 and 2 overlap on the speaker. Root cause: **no actor owns "which turn is live."**

This is the first of a collection (see `.scratch/conversation-state-object/`). Change 1 lands the full `Conversation` struct but keeps the conversational fields dormant; a later, gated change activates them for no-wake follow-ups. Affected code: `crates/radiobox-orchestrator` (Rust) and `satellite/src/wakeword.py` (Python). The VM is untouched; no content tier or VPN is involved.

## Goals / Non-Goals

**Goals:**
- Reify the turn/session as a single `Conversation` entity on the orchestrator, **absorbing** `ListenWindow` so liveness + duck/resume share one lock domain.
- Introduce a per-turn **epoch** minted at wake-detect; mirror it on the satellite as one scalar.
- Guarantee **at most one turn's response reaches the speaker** (satellite epoch-gate + kill-on-supersede).
- **Flush the capture queue** after dispatch so buffered retry audio cannot replay as a ghost wake.
- **Coalesce** a re-ask that matches a still-resolving turn instead of cancelling the good answer.
- Land the full struct shape with conversational fields **dormant** (`pending` always `None`).

**Non-Goals:**
- The no-wake follow-up window, `Clarification`/`pending` behaviour, the BBC clarify-on-failure UX — these are the next change.
- The wake-loop dispatch-path refactor and the XVF3800 AEC slice — sequenced separately; this change only *touches* the same `run_loop`, it does not restructure it.
- Multi-zone conversations — a single `Mutex<Conversation>` slot now; a zone-keyed map is deferred.
- Replacing the blocking `dispatch()` with a non-blocking loop — orthogonal; the queue-flush makes the current blocking loop safe without that refactor.

## Decisions

### Decision 1: Two identity axes, not one — `session_id` vs `epoch`

`listen_token` today tries to answer two different questions with one scalar and answers neither well. We split them:

```
  session_id  →  "is this the SAME conversation?"   (dedup, context-carry, ownership)
  epoch       →  "does this SUPERSEDE that?"         (liveness, override, playback gate)

      barge-in wake     = NEW  session_id, NEW epoch   → override (drop the old)
      buffered echo     = (no new session at all)      → killed at satellite (queue flush)
      same-intent retry = SAME session_id, status-dep  → coalesce or run
      follow-up reply   = SAME session_id, NEW epoch   → continuation  [dormant until next change]
```

Splitting the axes turns override / dedup / (later) continuation from races into table lookups. **Alternative considered:** keep one token and special-case retries — rejected, it is exactly the conflation that produced the bug.

### Decision 2: Bi-homed entity with a one-way contract

The entity cannot live in one place. The **semantic half** (identity, utterance, status, resume intent, dedup, and — later — context) wants a single owner: the orchestrator, which has the resolver, the LLM, and the transcript. The **reflex half** (current epoch, the live playback handle, the capture queue) *must* live on the satellite, because muting the speaker on barge-in cannot wait for a round-trip. The art is making the split a **one-way contract**, not two mutable copies racing:

```
   ORCHESTRATOR (owns Conversation)              SATELLITE (reflex mirror)
        │   push: {epoch, …}  ───────────────────────►  gate playback / re-arm mic
        │   ◄── report: {wake | captured(wav, epoch)} ──┤  facts, never decisions
```

The orchestrator pushes the epoch down; the satellite reports facts up (wake, capture, later follow-up-timeout). The satellite never makes a semantic decision — it only mirrors `epoch` and gates on it.

### Decision 3: `Conversation` subsumes `ListenWindow` (not a wrapper)

A single `Mutex<Conversation>` slot in `ServerState`. The struct absorbs the `PlaybackIntent` enum and `chime_ducked` flag verbatim, so liveness + resume live in one lock domain instead of hand-rolling consensus per facet. The full shape lands now; the conversational fields are present but dormant:

```rust
struct Conversation {                  // ServerState holds Mutex<Conversation>
    id: SessionId,                     // new on wake; survives follow-up turns
    epoch: Epoch,                      // u64, monotonic, bumped PER TURN at wake-detect
    phase: Phase,                      // Idle | Active{turn_id}  (AwaitingFollowUp dormant)
    deadline: Option<Instant>,         // unused this change; set when pending opens (next change)
    playback: PlaybackIntent,          // ABSORBED from ListenWindow
    chime_ducked: bool,                // ABSORBED from ListenWindow
    pending: Option<Clarification>,    // always None this change
    last_turn: Option<TurnEcho>,       // coalesce evidence (active this change)
}

enum Phase { Idle, Active { turn_id: Uuid }, AwaitingFollowUp }

struct TurnEcho { utterance: String, outcome: TurnOutcome, at: Instant }
```

`Clarification` (the dormant `pending` payload) is defined but never constructed this change. **Alternative considered:** wrap `ListenWindow` inside `Conversation` — rejected; two lock domains reintroduce the consensus problem the entity is meant to dissolve.

The satellite reflex mirror is just scalars:

```python
active_epoch: int            # drop any /play-canned or /speak whose epoch < this
current_playback: Handle     # kill on supersede (generalise today's _chime_process)
# expecting_followup / followup_deadline_ns are dormant until the next change
```

### Decision 4: Epoch granularity is per-turn, minted at wake-detect

Per-turn (not per-session) so that a mid-session barge-in can supersede even a follow-up. The epoch is bumped at wake-detect, the earliest point a new turn is known. **Alternative considered:** per-session epoch — rejected; it cannot express "supersede the follow-up I'm in the middle of."

### Decision 5: Queue-flush as a hard dependency of latest-wins

Latest-wins override is *unsafe* without queue hygiene: buffered echo of the system's own audio (or the user's own re-ask) would keep superseding the correct in-flight answer — an echo-livelock where the system cancels its own good responses forever. So the capture-queue flush (and/or short cooldown) after dispatch is not a nice-to-have; it is the precondition that makes the epoch override safe. The coalesce guard (Decision 6) is the orchestrator-side complement.

### Decision 6: Coalesce a re-ask that matches a still-resolving turn

"Same audio" (buffered echo) is killed at the satellite by the queue flush. "Same intent" (a genuine re-ask of a turn still computing) is handled at the orchestrator: if the new utterance matches `last_turn` while that turn is still `Resolving`, coalesce rather than supersede — do not kill the good answer. Transcript equivalence (exact vs normalised/fuzzy) is the one open knob, below.

### Decision 7: Split gate — canned at the satellite, Piper at the orchestrator

The single-response guarantee gates the two spoken-output paths at different actors, because they reach the speaker by different routes:

```
  canned /play-canned/<id>  →  orchestrator ──► SATELLITE sink   →  gate AT satellite (epoch on request, drop stale)
  Piper  /speak             →  orchestrator ──► Piper TTS svc    →  gate AT orchestrator (skip synth when superseded)
```

The bi-homed contract (Decision 2) assumed both responses flow through the satellite, but Piper prose does not: `tts_client.speak` POSTs to the separate Piper service (`tts_url`, :8091), which synthesises and plays the audio itself — confirmed by the long-standing `confirmation.rs` comment "Piper-rendered prose does NOT route through the satellite" (it is why that path already fires `/cancel-ack` to suppress the satellite's deferred ack). The satellite therefore cannot gate the Piper path; it never sees that audio.

So the canned path keeps the satellite-side epoch-gate (the satellite owns that sink and a slow round-trip could otherwise overlap two canned responses). The Piper path is gated **at the orchestrator dispatch point**: before invoking Piper for a turn's answer, the orchestrator compares the turn's epoch against the live `Conversation` epoch and skips synthesis when the turn was superseded. This keeps the work within the declared targets (orchestrator + satellite; the Piper service is untouched) and still honours the guarantee's intent — at most one response reaches the speaker. **Alternatives considered:** make the Piper service epoch-aware (rejected — adds a third target out of scope), or re-route Piper audio through the satellite (rejected — far larger change, its own future work).

### Decision 8: Coalesce promotes the in-flight answer's epoch, rather than dropping it

The coalesce guard (Decision 6) has an interaction with the per-turn epoch that the entity must resolve: turn 2's wake advances the satellite's active epoch to E2 *at its `/listening/start`*, before the orchestrator ever sees turn 2's utterance (which only arrives, post-ASR, at `/listen`). So by the time the orchestrator detects "this is a re-ask of still-resolving turn 1", turn 1's answer is already doomed — when it finishes and dispatches stamped E1, the satellite gate drops it (E1 < E2).

So coalescing is not merely "drop turn 2". It is: **drop turn 2's second response AND promote turn 1's answer to E2** so it survives the gate. Mechanism — a small module-level promotion `from_epoch → to_epoch`, written by `Conversation::try_coalesce` and consulted by `current_turn_epoch()`. Turn 1 still runs under task-local epoch E1, but `current_turn_epoch()` transparently remaps E1 → E2, so *both* dispatch paths (canned `/play-canned?epoch=` and the orchestrator Piper gate) see E2 with no call-site changes. Turn 1's answer then plays under the current epoch; turn 2 produced nothing; exactly one response reaches the speaker. The promotion is cleared when the in-flight turn completes.

`last_turn: TurnEcho` carries the in-flight turn's normalized utterance, its `Resolving|Resolved|Failed` outcome, and its epoch. Matching is **normalised** (lowercased, whitespace-collapsed) — the starting point for the "exact vs normalised" open question; a false negative just costs the user one extra turn (strictly better than two overlapping answers). **Alternatives considered:** turn 2 *adopts* turn 1's in-flight result future and serves it under E2 (rejected for this change — needs cross-request async coordination, more machinery and risk); roll the satellite's active epoch back to E1 (rejected — epochs are monotonic and there is no such satellite endpoint).

## Risks / Trade-offs

- **Coalesce false-negative (different transcript, same intent)** → the re-ask supersedes and the user waits one extra turn; acceptable, strictly better than two overlapping responses. Mitigation: start with exact/normalised match, tune later from logs.
- **Coalesce false-positive (same transcript, genuinely wants a redo)** → rare for voice; the redo still produces the same answer. Low harm.
- **Queue flush drops a legitimately-fast second command spoken right after a turn** → the post-turn cooldown window is short and bounded; a genuine new wake after the turn still triggers (asserted in the spec). Mitigation: prefer a targeted flush of *audio buffered during the in-flight turn* over a blanket cooldown if the cooldown proves too eager.
- **Single-slot `Mutex<Conversation>` contention** → one shared device = one conversation; contention is a non-issue at this scale. Multi-zone is explicitly deferred to a zone-keyed map.
- **Touching `run_loop` before the dispatch-path refactor** → this change must land FIRST so the refactor rebases onto the epoch-aware loop, not the reverse. The satellite footprint here is additive and small (epoch stamp, epoch-gate, queue flush); the orchestrator half (the entity) can start immediately and independently.
- **`ListenWindow` absorption is a behaviour-preserving refactor** → risk of regressing duck/resume. Mitigation: the existing `ListenWindow` invariants (D1–D5) and its tests are the regression surface; absorb under TDD with those tests green throughout.

## Migration Plan

1. Land the orchestrator `Conversation` struct and fold `ListenWindow` into it behind its existing tests (pure refactor, no behaviour change) — deployable on its own.
2. Add the epoch: mint at wake-detect, stamp on `/listen` dispatch and on every `/play-canned` / `/speak`, join to spans.
3. Add the satellite mirror + epoch-gate + generalised kill-on-supersede.
4. Add the capture-queue flush after dispatch and the coalesce guard.
5. Sequence: this change → wake-loop dispatch-path refactor → the (gated) follow-up change. Rollback is per-step; the epoch field is additive, so a satellite that ignores it degrades to today's behaviour.

## Open Questions

- **Queue hygiene shape**: hard flush vs short post-turn cooldown vs both? (Recorded as a spec-level allowance; pick during implementation from `wakeword.py` queue behaviour.)
- **Coalesce equivalence**: exact transcript match vs normalised/fuzzy? Start exact-normalised; revisit from production logs.
