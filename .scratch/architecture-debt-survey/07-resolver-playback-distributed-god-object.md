# Resolver: playback.ts is a distributed god object — 13 modules sharing mutable module state via *Internal setters

Status: ready-for-agent for unit 0.5 ONLY (2026-09-28 — placements scout + ADR draft, see below); unit 1 (Spawn) stays blocked until Maz approves the ADR — was: ready-for-human (2026-09-28 — unit 0 ratchet test LANDED 22dbab42 (`resolver/tests/unit/playbackSeamRatchet.test.ts`, pins 24 `__*ForTests?` seams + 16 `playback.js` importers, fails in both directions); gate `make deploy-vm` + `make test-all` EXIT=0 2026-09-27; Pi deploy triggered 2026-09-28. Next, human-facing: the three placements scout (null-audio flag, live-shim reopen attempts, pause intent across a respawn) + ADR draft under `docs/adr/` for Maz to review; then unit 1 Spawn becomes `ready-for-agent`; a week of Pi soak between units) — was: ready-for-human (design decided 2026-09-27, Maz — lifecycle-first ownership split, inner-out, ADR + scratch programme not an OpenSpec change; next: scouting pass on the three unplaced items + ADR draft for review, then unit by unit `ready-for-agent`; the ratchet test (unit 0) is loop-able now) — was: ready-for-human (triaged 2026-09-13)
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (the P1 line-count split moved complexity instead of hiding it)

## Problem

`resolver/src/playback.ts` (260) ↔ `spawnPlayback.ts` (241) ↔ `mpvProcess.ts`
(171) ↔ `mpvIpc.ts` (219) ↔ `mpvEvents.ts` (216) ↔ `seek.ts` ↔ `volume.ts` ↔
`pauseResume.ts` ↔ `watchdog.ts` ↔ `watchdogRespawn.ts` ↔ `liveShimReopen.ts` —
a mutual-import knot where every module imports `playback.js` and it imports
most of them back. Because ESM live bindings are read-only, the split forced
`setCurrentStateInternal`, `setCurrentContentRefInternal`,
`setNullAudioPlaybackActive`, `setMpvProcessInternal` (`playback.ts:93-99,
240-246`; `mpvProcess.ts:18-22`) plus a hand-enforced "No-reentrancy rule"
documented twice (`playback.ts:66-79`, `mpvProcess.ts:26-38`). File headers say
it outright: "Extracted verbatim from playback.ts (decompose-oversized-source-
files)" — this was a line-count split, not a seam split. This is the concrete
evidence for what .scratch/archive/oversized-source-files Decision 2 suspected.

Testability tax: the tested modules needed **22 exported `__*ForTests` seams**
(mpvProcess, mpvIpc, playback, zone, watchdog*, liveShimReopen, volume, seek).
The back-door count is itself the measure of the missing seam. Meanwhile
`spawnPlayback.ts`, `mpvIpc.ts`, `mpvArgs.ts` have no unit tests at all.

Related in the same family:
- `zone.ts` (619 lines): five concerns (preference persistence, startup
  discovery, zone mutation + AirPlay lifecycle, librespot event state machine,
  reachability polling, pw-dump/pactl shell adapter) over eight module-level
  `let`s. Its `PipeWireController` interface has ONE impl + test fakes (a
  hypothetical seam) while the genuinely varying thing (kitchen vs living_room)
  is `if (zone === …)` branches with no interface.
- Import-time side effects: `mpvProcess.ts:190-206` installs process signal
  handlers at module scope; `mpvIpc.ts:10` hard-codes one global
  `/tmp/mpv-ipc.sock`; `index.ts:161-171` constructs the resolver at load.
  Any test importing playback installs three signal handlers.

## Deepening opportunity

One `PlaybackSession` object owning state + mpv handle + queue, with the
extracted modules taking it as a parameter instead of importing globals. Most
`__*ForTests` exports and all four `*Internal` setters disappear for free; the
no-reentrancy rule becomes a method-level invariant instead of caller lore.
For zone.ts: split out the librespot event machine and the shell adapter; make
zone behaviour a per-zone strategy.

## Comments

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid; the knot got denser with every feature since Aug 30.**
  - Sizes: playback 283 (was 260), spawnPlayback 289 (241), mpvIpc 222, mpvEvents 226, watchdog 357, watchdogRespawn 196, liveShimReopen 237. **9 of 10 sibling modules import `playback.js`** (mpvIpc is the exception; mpvArgs also imports it type-only); playback.ts imports 7 of them back. The cycles do not all go through playback: mpvIpc↔mpvEvents, watchdog↔watchdogRespawn, spawnPlayback↔watchdogRespawn, seek↔liveShimReopen, and a new 3-cycle watchdog→spawnPlayback→watchdogRespawn→watchdog.
  - Setters: all four `*Internal` setters still exist (`playback.ts:105,109,271`, `mpvProcess.ts:20`) plus `killMpvInternal` (`mpvProcess.ts:36`). The no-reentrancy rule's full text is now in `playback.ts:89-91` and `serial.ts:13-15`; `mpvProcess.ts:27` points at it. `setCurrentStateInternal` is now also used as a **test seam** (5 calls in `tests/unit/episodeMemoryHooks.test.ts`).
  - `__*ForTests` seams: **23** (was 22) — liveShimReopen 4, mpvEvents 3, playback 3, mpvIpc 2, mpvProcess 2, spawnPlayback 2, watchdog 2, watchdogRespawn 2, seek 1, volume 1, zone 1.
  - "No unit tests" claim: **wrong for mpvArgs** (tested in `playback.test.ts` since 2026-07-25) and **partly wrong for spawnPlayback** (`resumeStartOpts` tested; seams imported). Holds in substance for mpvIpc: the transport (`connectIpc`, framing, pending ledger) has no direct test.
  - zone.ts: 619 lines, unchanged since 2026-06-11; **12** module-level `let`s (not 8 — wrong when written); one `PipeWireController` impl + 3 test fakes; 11 comparisons against `'kitchen'`/`'living_room'`, 6 of them `if` branches.
  - Import-time side effects hold (`process.on` at `mpvProcess.ts:153-171`; `IPC_SOCKET_PATH` at `mpvIpc.ts:10`, now also imported by mpvArgs; `createResolver` at `index.ts:167-178` plus Fastify, `EpisodeMemory.fromEnv`, route registration at load).
  - "Extracted verbatim from playback.ts" header: **10 files** (+ watchdogRespawn "from watchdog.ts", + liveShim.ts:166 "Moved verbatim"). After 225/84 changed lines the watchdog/watchdogRespawn headers are no longer accurate, and `watchdog.ts:1-4` still describes the removed rate-limit bookkeeping.
  - What the four commits since Aug 30 did to the knot: 6052d41d (heard-aware episode play) deliberately took state as a parameter and cites this issue — no new setter. 0ae836d2 added a module-level `lastSpawnOpts` let + 1 seam. **08b10e95 (stall backoff, 09-24) added 3 intra-knot edges, none removed, a production accessor `getWatchdogTracker()` handing the mutable tracker to watchdogRespawn, a module-level `pendingBackoffRespawn` let, and 2 seams.** One upside: `evaluateTerminalDuringEpisode(tracker, url, now)` is a pure, directly testable decision. bb668938 only exported constants.

- 2026-09-27 (Maz, via Claude): **decision — how the split is grouped and how it lands.**

  **Grouping: lifecycle first, domain second.** Lifecycle decides who creates, resets and destroys a piece of state, and that is where this code has bitten (bookings that outlive the episode, zombie re-registration, stale handles, the hand-written reset trios). Domain decides which module inside a lifecycle scope owns it. The knot's state falls into three *nested* scopes; a parent owns its children, so ending an episode tears down its spawn and its watchdog booking without anyone calling a reset. Rejected alternatives: a single `PlaybackSession` object (five machines in one class — the airplay sidecar's shape, issue 10); domain-only grouping (transport is spawn-scoped but resilience is episode-scoped, so each domain object would manage its own resets across spawn boundaries — today's problem in a different coat).

  | Scope | Lifetime | State it owns today | Domain modules inside it |
  |---|---|---|---|
  | **Player** | resolver process | serial queue, IPC socket path, signal handlers, config | `serial`, `mpvArgs`, boot (`index.ts`) |
  | **Episode** | one piece of content, `/play` → `/stop` or content change | content ref, requested start/resume options, playing/paused intent, watchdog tracker + backoff index, pending backoff-respawn timer, live-shim reopen attempts | `watchdog`, `watchdogRespawn`, `liveShimReopen`, `pauseResume`, `seek` |
  | **Spawn** | one mpv process (an episode may run several via respawn) | child handle, IPC connection + pending-command ledger, event observers, last spawn options, exit handling | `spawnPlayback`, `mpvProcess`, `mpvIpc`, `mpvEvents` |

  Outside the knot, and staying outside as peers of Player: zone / volume routing and the null-audio flag (output routing, process lifetime, own persistence); episode heard-state (`episodeMemoryHooks`, already parameterised, persisted across processes). `zone.ts` is its own item later, not part of this.

  **Rules the ADR records:** (a) state lives in the scope that resets it; (b) sibling modules never import `playback.js` — they take the scope object they operate on as a parameter; (c) the no-reentrancy rule becomes "the Player feeds the Episode one event at a time through the serial queue", enforced by construction, not by comment.

  **Placements still to confirm by reading (10 min each, before the ADR):** the null-audio flag (routing or episode?); live-shim reopen attempts (episode or spawn?); whether pause intent survives a respawn today (decides episode vs spawn for playing/paused).

  **Not an OpenSpec change.** Specs describe user-facing capabilities, not components, and 05 set the precedent (scratch issue + seams, no change). The design goes in an ADR under `docs/adr/`; this file's programme staging below is what the loop follows. The ONE OpenSpec change is the Episode state machine at the end (unit 4), because it carries spec-visible behaviour: pause cancelling a booked respawn (`bbc-live-stall-recovery/04`), what a zone switch does mid-outage, resume position across respawns. It lands on the new shape, so it comes last.

  **Order: inner-out, one scope per unit, one module per commit.** Factoring Player first would wrap the existing globals in a facade and remove nothing; factoring Spawn first yields a real object with a real constructor immediately.
  0. **Ratchet test** (loop-able now, no design dependency): a vitest test that counts `export … __*ForTests` seams (23 today) and modules importing `playback.js` (10 today) and fails when either count goes UP. Precedent: `scripts/check_single_quadlet_source.sh`. Makes the on-touch rule enforceable while the seams land.
  1. **Spawn**: `spawnPlayback` + `mpvProcess` + `mpvIpc` + `mpvEvents` become one object owning the child, IPC connection + ledger, observers and spawn options; tests build a Spawn with a fake mpv; the transport seams (2+2+2+3) die. Transitional: the Spawn instance sits in the one module-level variable where the mpv handle sits today — one global instead of four, gone at unit 2.
  2. **Episode**: owns exactly one Spawn plus content ref, intent, watchdog tracker, booked respawn, reopen attempts; `watchdog`, `watchdogRespawn`, `liveShimReopen`, `pauseResume`, `seek` take an Episode; the resilience seams die; the reset trios and `resetWatchdogLedger()` calls disappear because ending the Episode drops the Spawn.
  3. **Player**: the serial queue feeding one Episode at a time; boot side effects (`process.on` handlers at `mpvProcess.ts:153-171`, `createResolver` at `index.ts:167-178`) move behind an explicit `start()`. Small by then; touches how `index.ts` boots and how tests import, so its own critic pass.
  4. **Episode state machine** (OpenSpec change): `episodeStep(state, event) -> actions` over events play / stop / pause / unpause / mpv-exit / stall / timer-fired / zone-change, same shape as `turn_policy` and `turn_decision`; `evaluateTerminalDuringEpisode(tracker, url, now)` from 08b10e95 is already a piece of it. Fixes `bbc-live-stall-recovery/04` as a table row.

  **Gate per unit:** the seam workflow as used for 08/09 (opus-implementer → adversarial-critic → abandon-and-retry once → `make test-local`), then `make test-all`, then **a Pi deploy and about a week of real listening before the next unit starts**. This is the live audio path; per-scope soak is the main reason to land it in units rather than one change — one big change gives one big soak with nothing to bisect.

  **Sequencing:** after the 08/09 workflow finishes and `make test-all` is green. `bbc-live-stall-recovery/04` waits for unit 4 rather than adding another edge to the current shape.

### 2026-09-27 — P0 ratchet landed

`resolver/tests/unit/playbackSeamRatchet.test.ts` walks `resolver/src/**/*.ts` and pins **PINNED_TEST_SEAMS = 24** and **PINNED_PLAYBACK_IMPORTERS = 16**. Definitions: a *seam* is an `export const|let|var|function|class` named `/^__\w+ForTests?$/` (catches all 23 `…ForTests` plus `mergedSearch.ts:__searchLegsForTest`; `tier1Rss.resetFeedCacheForTests` has no `__` prefix and is not counted). An *importer* is a module with a `from`/bare `import`/dynamic `import()` specifier equal to `./playback.js` or ending `/playback.js` (comment mentions don't count). The Aug-30 figures (23/10) differ because the tree grew / counted differently. Fails both ways: above pin "a new … was added — refactor it out (see 07)", below pin "… lower PINNED_* to N in this commit"; both list file:name. Mutation: `export const __probeForTests = 1` in urls.ts → red "a new test seam was added … found 25, pinned 24 / src/urls.ts:__probeForTests"; `import './playback.js'` in urls.ts → red "a new playback.js importer was added … found 17"; un-exporting seek's seam → red "lower PINNED_TEST_SEAMS to 23". All reverted with `jj restore`. `npm run build && npm test` green (985 + 18 contract), size tripwire passes. No production code touched.

- 2026-09-28 (Claude): Pi deploy of everything landed 2026-09-27 (08 R1–R7 + gate, 09 S1–S8, 11 free parts, this file's unit 0) triggered by Maz. Unit 0 is test-only, so the soak that matters for this programme starts at **unit 1 (Spawn)**; the placements scout (null-audio flag, live-shim reopen attempts, pause intent across respawn) and the ADR draft remain the next human-facing steps before unit 1 goes `ready-for-agent`. `bbc-live-stall-recovery/04` is now labelled as waiting for unit 4.

## 2026-09-28 — unit 0.5 ready-for-agent: placements scout + ADR draft

Deliverables, one commit (docs only):
1. Answer the three placement questions by reading the code, with file:line
   evidence, in this file: (a) the null-audio flag — routing peer or Episode
   state? (b) live-shim reopen attempts — Episode or Spawn? (c) does pause
   intent survive a watchdog respawn today — decides whether playing/paused is
   Episode or Spawn state. If any answer contradicts the scope table above,
   say so; don't bend the answer to fit the table.
2. Draft `docs/adr/0001-resolver-playback-lifecycle-scopes.md` (the directory
   does not exist yet; use the `domain-modeling` skill's ADR format), status
   **Proposed**: the Player ⊃ Episode ⊃ Spawn scopes, the three rules (state
   lives in the scope that resets it; siblings never import `playback.js`; the
   no-reentrancy rule enforced by the serial queue), the placements from (1),
   the inner-out unit order, and the ratchet test as the progress measure.
3. Draft the unit 1 (Spawn) spec in this file, ready to flip to
   `ready-for-agent` once the ADR is accepted.

**Human gate:** Maz reviews and accepts the ADR before unit 1 is dispatched.
Programme cadence is unchanged: a week of Pi soak between units 1–4.
