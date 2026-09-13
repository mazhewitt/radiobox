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
