# Resolver: playback.ts is a distributed god object — 13 modules sharing mutable module state via *Internal setters

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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
