## Why

Two follow-ups from earlier playback work were deferred and have now been confirmed open against the current code. Both make the playback path measurably less reliable or less measurable, and both are small enough that bundling them is cheaper than threading two parallel changes through review and deploy.

1. The 2026-05-16 `fold-playback-serial-into-seam` change extended `playbackSerial` to the six public mutating ops but explicitly left the watchdog teardown paths (`performWatchdogRespawn` and the spawn-to-playing `setTimeout`) outside the queue. The carve-out is documented in the playback spec at `openspec/specs/playback/spec.md` line 409 and tracked at `.scratch/playback-watchdog-respawn-outside-queue/`. As a result, when a watchdog tick or spawn-timeout fires while a queued `pause`/`duck`/`unpause` body is mid-`sendIpcCommand`, the IPC socket can be closed under the in-flight body — surfacing as sporadic `IPC command failed: write EPIPE` errors and stale `currentState.state` after long radio sessions (duck-on-wake overlapping watchdog).
2. The orchestrator's `PlaybackControlSkill` regex-claim works for the production wakeword path (the wake-phrase strip handles `"Jarvis, stop."` → `"stop."` cleanly) but diverges on the `/say` and corpus-replay paths, which bypass the wake-phrase strip and leave `"jarvis stop"` in the normalised utterance — failing the anchored `^(?:stop|bye)$` regex and falling through to the LLM aggregator (~3–4 s vs ~0 s). This is a measurement-trap: the corpus replay is how we triage routing regressions, so divergence between `/say` and the wake path silently inflates aggregator-load numbers.

Now is the right moment because (a) the watchdog race is the only outstanding `fold-playback-serial-into-seam` follow-up and the parent change's invariant claim is not fully delivered without it, and (b) the latency-budget corpus replay just surfaced the `/say` divergence and the fix is one filler-list edit plus tests.

A third deferred item, `.scratch/playback-control-skip-volume-pi-verify/`, is already closed in fact (the parent archive ran §12.1–§12.14 on the kitchen Pi on 2026-05-17 — commit `4120a4d`). The scratch directory is stale and will be deleted in the same commit; no spec or code change is needed for it.

## What Changes

- Wrap `performWatchdogRespawn`'s kill→settle→respawn sequence through `playbackSerial`, using `*Body` variants to avoid queue re-entry, so a watchdog respawn cannot tear down the mpv IPC socket while a queued mutator body is in flight.
- Apply the same treatment to the spawn-to-playing `setTimeout` callback: route its `killMpv` through the queue.
- Extend the playback unit test (`resolver/tests/unit/watchdog.test.ts`) to fire a queued `duck` concurrently with a watchdog-driven respawn and assert no IPC-on-closed-socket error surfaces.
- Extend the orchestrator's lead-filler normalisation (`FILLER_LEAD_RE` in `crates/radiobox-orchestrator/src/skills/shared.rs`) to also strip a leading wake-word j-word (`jarvis|java|javid|jevis|jeremy|jericho|jarbis` — the same set the wake-phrase strip handles), so a `/say` or corpus-replay utterance like `"Jarvis, stop."` normalises to `"stop"` and hits the regex claim.
- Add regression cases on `PlaybackControlSkill::match_regex` for `"Jarvis, stop."`, `"Jarvis stop"`, `"jarvis pause"`, `"jarvis louder"`, `"jarvis next"`.
- Delete `.scratch/playback-watchdog-respawn-outside-queue/`, `.scratch/playback-control-regex-misses-jarvis-stop/`, and `.scratch/playback-control-skip-volume-pi-verify/` as part of the same commit (the last is already closed in fact; the first two are closed by this change).
- Remove the watchdog carve-out paragraph at `openspec/specs/playback/spec.md` line 409 once this change archives — the carve-out it documents no longer exists.

No breaking changes. No new feature flags. No deployment-shape change (resolver image rebuild covers Item 1; orchestrator image rebuild covers Item 2; standard `make deploy-utm` then `make deploy-pi`).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `playback`: Remove the watchdog-respawn / spawn-timeout carve-out from the "playback mutators serialize through a single FIFO queue" requirement. Add a requirement that watchdog-driven teardowns (`performWatchdogRespawn`, spawn-to-playing timeout) also execute through `playbackSerial`, so no internal timer-driven kill can race with a queued caller-initiated mutator. Phase 3 (on-VM containers); deployment targets are the resolver container on UTM and Pi.
- `skill-routing`: Strengthen the `PlaybackControlSkill` regex-claim contract so it succeeds on `"Jarvis, <verb>"` and the common Whisper j-word mishearings via `normalise_utterance`, independent of whether the wake-phrase strip ran upstream. This closes the `/say` vs. wakeword divergence that the corpus replay surfaced. Phase 3; orchestrator-only change.

## Impact

- **Code**:
  - `resolver/src/playback.ts` — refactor `performWatchdogRespawn` and the spawn-timeout `setTimeout` to enter `playbackSerial`. Likely introduces a `killMpvInternal` (no queue) variant called from inside queued bodies; the public `killMpv` either stays as-is at internal-only call sites or wraps internally. Care: `startPlayback` itself queues, so the watchdog body must call `startPlaybackBody` to avoid deadlock — same pattern the parent change already uses.
  - `resolver/tests/unit/watchdog.test.ts` — extend with a duck-during-respawn concurrency test.
  - `crates/radiobox-orchestrator/src/skills/shared.rs` — extend `FILLER_LEAD_RE` to include the j-word set.
  - `crates/radiobox-orchestrator/src/skills/playback_control.rs` — add regression tests covering `"Jarvis, <verb>"` variants.
  - `openspec/specs/playback/spec.md` — once archived, the `## Out of scope` paragraph at the watchdog carve-out is removed by `sync`.
  - `openspec/specs/skill-routing/spec.md` — once archived, the normalisation behaviour described in the modified requirement is reflected.

- **APIs / deployment**:
  - No HTTP route changes; no resolver-facing or orchestrator-facing contract changes.
  - Resolver and orchestrator container images rebuild and ship via `make deploy-utm` then `make deploy-pi`. Standard image-rev tag bumps; no Ansible role changes.

- **Risk**:
  - Item 1: Medium. The queueing change is mechanical but the watchdog path is one of the harder-to-reproduce races in the codebase. Mitigation: the new concurrency test fails before the fix and passes after, and the queue-wrapping pattern is the same one the parent change already established.
  - Item 2: Low. A filler-regex edit + Rust unit tests; no runtime path outside `PlaybackControlSkill::match_regex` is affected.

- **Content tiers**: None. This change does not cross the Tier 1/2/3 boundary.
