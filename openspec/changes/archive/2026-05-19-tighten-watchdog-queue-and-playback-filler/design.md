## Context

This change closes two follow-ups documented in `.scratch/`:

- `.scratch/playback-watchdog-respawn-outside-queue/` (Status: ready-for-agent, Risk: Medium) — the 2026-05-16 `fold-playback-serial-into-seam` change widened `playbackSerial` to the six caller-initiated mutators but left two internal teardown paths outside the queue (the watchdog respawn and the spawn-to-playing timeout). The carve-out is currently documented in `openspec/specs/playback/spec.md` line 409 with an explicit pointer to that scratch file.
- `.scratch/playback-control-regex-misses-jarvis-stop/` (Status: needs-triage) — surfaced by the `tighten-voice-turn-latency-budget` corpus replay (corpus_replay_nvfp4.json), where `"Jarvis, stop."` was routed through the LLM aggregator (~3–4 s) instead of regex-claiming (~0 s).

The third scratch issue in this family, `.scratch/playback-control-skip-volume-pi-verify/`, is already closed in fact: the parent archive at `openspec/changes/archive/2026-05-17-playback-control-skip-volume/tasks.md` §12.1–§12.14 ran the full Pi voice e2e on the kitchen Pi on 2026-05-17, signed off per item. Commit `4120a4d` is titled "Archive playback-control-skip-volume — unified host volume, validated on kitchen Pi". This change deletes that scratch directory as housekeeping; no design needed.

Affected directories:

- `resolver/src/playback.ts` — TypeScript playback module, ~1300 LoC, contains `playbackSerial`, the six public mutators, the watchdog state, `performWatchdogRespawn`, `spawnTimeoutTimer`, and `killMpv`.
- `resolver/tests/unit/watchdog.test.ts` — existing watchdog unit tests; the concurrency test is a new sibling case.
- `crates/radiobox-orchestrator/src/skills/shared.rs` — Rust `normalise_utterance` and `FILLER_LEAD_RE`.
- `crates/radiobox-orchestrator/src/skills/playback_control.rs` — `PlaybackControlSkill` regex-claim and its tests.

No new dependencies. No deployment-shape change. No spec to other capabilities.

## Goals / Non-Goals

**Goals:**

- Watchdog-driven respawn and spawn-to-playing timeout teardowns of `mpvProcess` execute through `playbackSerial`, so an internal timer cannot tear down the mpv IPC socket while a queued caller-initiated mutator body is running.
- The new resolver unit test (a queued `duck` concurrent with a watchdog respawn) fails on the current code path and passes after the fix.
- `"Jarvis, <verb>"` and the common Whisper j-word mishearings regex-claim to `PlaybackControlSkill` regardless of whether the utterance arrived via the wakeword pipeline or via `/say` / corpus replay.
- The corpus replay harness's routing numbers reflect production routing — `/say` no longer silently inflates aggregator-load metrics for utterances that production wakeword routes via regex.

**Non-Goals:**

- Refactoring `playRoute.ts`'s Fastify `onSend` hook (does not call playback mutators).
- Refactoring mpv property-change event handlers (do not call mutators).
- Removing the LLM-aggregator dispatch path for unrecognised playback verbs — that is the "picker as overlay, not replacement" safety net, intentionally preserved.
- Changing the wake-phrase strip itself (it already handles the production case; the change is the per-skill normaliser).
- Pi-only carve-outs or feature flags — both fixes ship to UTM and Pi identically via the standard Quadlet image rebuild.
- Backward-compatibility shims — no deployed consumers depend on the current race or the current regex-miss.

## Decisions

### Decision: Wrap kill-then-respawn in a single `playbackSerial(...)` body, not two separate enqueues

The watchdog respawn is a logically atomic sequence: kill mpv → settle delay → start playback again. If we enqueue `killMpv` and `startPlayback` as two separate `playbackSerial(...)` calls, another caller-initiated mutator (e.g., a queued `pause`) could be admitted between them, attempting to send IPC to a process that is being respawned. Wrapping the full sequence in one queue body preserves the atomicity that the existing `watchdogRespawnInFlight` flag implicitly assumed.

The catch is re-entrancy: `startPlayback` itself queues. Calling it from inside a queue body would deadlock. The established pattern from `fold-playback-serial-into-seam` is `*Body` variants (private, non-queueing) that the public wrapper enters through the queue. We follow the same pattern for the kill helper: introduce `killMpvInternal` as the no-queue body and have `performWatchdogRespawn` (now inside the queue) call `killMpvInternal` + `startPlaybackBody`.

The existing public `killMpv` is only called from internal sites today (`startPlayback`, the spawn-timeout, the watchdog respawn, `stopPlaybackBody`). After this change, two of those (watchdog respawn body, spawn-timeout body) call `killMpvInternal` directly because they're already inside the queue; the others stay on `killMpv`. We do NOT need to make `killMpv` queue-aware (it's already called only from inside queued bodies via the `*Body` paths).

**Alternative considered:** higher-order wrapper — `withPlaybackSerial(fn)` that knows about re-entry. Rejected: adds indirection for one new call site; the explicit `playbackSerial(() => ...)` form is already idiomatic in this file (per the parent change's design.md).

### Decision: Spawn-to-playing timeout enters the queue at fire time, not at schedule time

The spawn-to-playing `setTimeout` is armed inside `startPlayback`'s body (which is already queued). Scheduling the timer there is fine — the timer fires later, after the start body has released the queue. When the timer fires, its kill body MUST then re-enter the queue (`playbackSerial(...)`) before touching `mpvProcess`.

This means the spawn-timeout body looks like:

```ts
spawnTimeoutTimer = setTimeout(() => {
  void playbackSerial(async () => {
    if (currentState.state !== 'loading') return  // re-check inside queue
    await killMpvInternal('SIGTERM')
    transitionTo('error', { reason: 'playback_failed_to_start', message: '...' })
  })
}, SPAWN_TO_PLAYING_TIMEOUT_MS)
```

The `currentState.state !== 'loading'` re-check moves inside the queue because state could have transitioned during the wait for the queue slot.

**Alternative considered:** drop the spawn-timeout entirely and rely on the watchdog. Rejected: the spawn-timeout's job is to surface `playback_failed_to_start` during a stuck `loading` state where the watchdog (which only ticks during `playing`) doesn't help.

### Decision: Extend `FILLER_LEAD_RE`, not `normalise_utterance` itself

The `FILLER_LEAD_RE` regex at `shared.rs:28-30` already handles a leading-filler set. The leading wake-word jword is structurally the same concern: a wake/discourse prefix the speaker prepended that does not change the command semantics. Adding the jword set to that regex (as a separate branch alternation) keeps the change narrow and local, with no new code paths.

The regex becomes (illustrative):

```rust
^(?:please|okay|ok|yeah|yes|um|uh|er|hey|jarvis|java|javid|jevis|jeremy|jericho|jarbis)[,.!?\s\-]+
```

Note the trailing class `[,.!?\s\-]+` — the strip requires at least one separator after the filler, so a bare `"jarvis"` alone (no command) does NOT match this branch (it falls through and normalises to `"jarvis"`, which fails the playback regex and routes to the aggregator — the right behaviour for a wake-only utterance).

**Alternative considered:** add a separate `LEADING_JWORD_RE` to mirror the wake-phrase strip's `j\w+` pattern. Rejected: more code, more divergence from the existing filler-strip pattern. The closed jword list is short enough to enumerate; if we later need the broader `j\w+` fallback, we can revisit.

**Alternative considered:** call `wake_phrase::strip` from `normalise_utterance` directly. Rejected: cross-module coupling, and the wake-phrase strip's job (peeling a satellite-preroll-introduced wake phrase off a raw transcript) is conceptually distinct from per-skill input normalisation. Keeping the two strips independent preserves the layering.

### Decision: Spec changes are scoped to `playback` (resolver) and `skill-routing` (orchestrator) — no new capability

Neither item introduces a new user-facing capability; both tighten existing ones. The `playback` spec already covers `playbackSerial`'s coverage; this change extends that coverage. The `skill-routing` spec already covers `PlaybackControlSkill`'s regex-claim contract; this change adds a normalisation requirement that the existing requirement implicitly depended on.

The new playback requirement ("Watchdog and spawn-timeout teardowns execute through the playback queue") is a sibling of the existing "Resolver serializes all caller-initiated mutating playback operations" requirement, and the existing requirement's carve-out paragraph is rewritten to point at the new sibling.

The new skill-routing requirement is layered onto the existing `normalise_utterance` semantics — separate `### Requirement:` block, so future regex-claim skills inherit the normalisation behaviour without each one re-declaring it.

## Risks / Trade-offs

- **Risk:** Wrapping the watchdog respawn in `playbackSerial` introduces a deadlock if some other queued body indirectly triggers a watchdog tick that then waits for the same body. → **Mitigation:** the watchdog tick uses `setInterval`, fires on its own event loop tick, and reads state via plain reads (no queue entry). The `watchdogRespawnInFlight` flag is set synchronously before `playbackSerial` is called, so a second tick aborts before reaching the queue. We're not adding any code path where a queued body awaits the watchdog tick.

- **Risk:** `killMpvInternal` is called from two places (watchdog respawn body, spawn-timeout body) and both rely on the caller being inside the queue. A future developer adds a third caller outside the queue and reintroduces the race. → **Mitigation:** docstring on `killMpvInternal` says "MUST be called from inside `playbackSerial`"; the public `killMpv` stays as the safe entry point. Same "convention, not lint-enforced" risk the parent change already accepted (per spec line 438).

- **Risk:** Adding `jarvis` to `FILLER_LEAD_RE` accidentally swallows a real utterance that starts with the literal word "jarvis". → **Mitigation:** in single-household kitchen deployment, there is no realistic utterance where "jarvis" appears at the start as content rather than as a wake-word echo. The mid-utterance case is preserved by the regex anchoring (`^`). If a counterexample surfaces, the family-taught corpus is small enough that we'd see it within a day.

- **Trade-off:** The fix to Item 2 makes `/say` and corpus replay match production routing for `"Jarvis, <verb>"`, but does NOT make them match production for cases where the wake-phrase strip handles things that the per-skill normaliser doesn't (e.g., the strip's "everything after the last wake phrase" behaviour). This is a deliberately partial parity: the goal is to remove the specific measurement trap that surfaced in the latency-budget corpus replay, not to make `/say` a perfect simulator of the wakeword path.

- **Trade-off:** The watchdog fix preserves the existing `WATCHDOG_RESPAWN_SETTLE_MS` delay inside the queue body. That means any caller-initiated mutator queued during a watchdog respawn waits the full settle time before executing. In practice the settle is small (~500 ms) and watchdog respawns are rare (the unit test is a synthetic race); the alternative — running the settle outside the queue — would reopen the race we're closing.
