# Resolver: playback.ts is a distributed god object — 13 modules sharing mutable module state via *Internal setters

Status: ready-for-human (step 2 ARCHIVED 2026-11-15, soak clean; next is Maz's: the live rewind check (`live-rewind-lands-on-target` 4.3) and the live pause/resume check (`live-resume-where-paused` 3.4), archive both, then ask for the unit A refinement) — was: measured 2026-11-14 by the scratch-loop, archive not run — was: ready-for-agent for the step-2 ARCHIVE ONLY (refined 2026-11-11, Maz — **option A: archive step 2 now (soak comparison + archive + spec diff); refactor unit A becomes ready-for-agent only after `live-rewind-lands-on-target` and `live-resume-where-paused` are archived, with pins re-derived then; units B–D decided one at a time after each soak**; see "## Refined 2026-11-11" at the bottom) — was: step 2 ON THE PI 2026-09-30 (Maz deployed from the clean default workspace at cbf6b162; Pi up and working; `make verify-pi` EXIT=0 (ok=80 changed=0 failed=0; read-only confirmed; WhatsApp bridge active, unpaired-WARN skipped)); soak until ~2026-10-07, then archive `resolver-playback-pause-and-respawn-fixes` (+ task 10.5 spec diff), then refactor unit A — was: step 2 code landed 2026-09-30 (rows row A c12e9094, row B 9c48067d, row C 3773b356, row D 44837b8c, row E 8d67b158, rows F+I 7638b1f8, row G 312bb64c, row H (resolver) 1737ae9f, row H (orchestrator) 0cb6a827); final gate RED environment (make test-all EXIT=2 after clean deploy-vm); Pi deploy + ~1 week soak outstanding (Maz), then archive + refactor unit A — was: step 1 (test harness) LANDED 2026-09-30 (harness b924b118fae48c164f8f501fc36dcfe65e86247f, liveshim dec6d2e608029aa760a8e7485514b000bc99c268, core 3bdb34266175a93ed134f799a2bcedab26afab8f, stall 551f347a4377b32c2400bd306e6431ef7e20e7b3; make test-all EXIT=0); step 2 = openspec/changes/resolver-playback-pause-and-respawn-fixes now ready-for-agent — was: ready-for-agent for step 1 ONLY (2026-09-29 — Maz decided step 2's four open questions: rows F–I in `resolver-playback-pause-and-respawn-fixes`, with tasks and spec deltas; step 2 now waits only for step 1; refactor units wait for step 2's soak) — was: ready-for-agent for step 1 ONLY (2026-09-29 — ADR 0001 ACCEPTED by Maz; middle scope renamed Episode → Playout at acceptance; step 1 test harness is loop-able; step 2 = OpenSpec change `resolver-playback-pause-and-respawn-fixes`, waits for step 1 and for Maz on its open questions; refactor units wait for step 2's soak) — was: ready-for-human (2026-09-29 — Maz reviewed ADR 0001: programme reordered test-harness → behaviour fixes (OpenSpec) → refactor; ADR revised, awaiting acceptance; dispatch nothing) — was: ready-for-human (2026-09-29 — unit 0.5 done: placements scout + ADR 0001 Proposed; Maz to review/accept the ADR, then unit 1 Spawn → ready-for-agent) — was: ready-for-agent for unit 0.5 ONLY (2026-09-28 — placements scout + ADR draft, see below); unit 1 (Spawn) stays blocked until Maz approves the ADR — was: ready-for-human (2026-09-28 — unit 0 ratchet test LANDED 22dbab42 (`resolver/tests/unit/playbackSeamRatchet.test.ts`, pins 24 `__*ForTests?` seams + 16 `playback.js` importers, fails in both directions); gate `make deploy-vm` + `make test-all` EXIT=0 2026-09-27; Pi deploy triggered 2026-09-28. Next, human-facing: the three placements scout (null-audio flag, live-shim reopen attempts, pause intent across a respawn) + ADR draft under `docs/adr/` for Maz to review; then unit 1 Spawn becomes `ready-for-agent`; a week of Pi soak between units) — was: ready-for-human (design decided 2026-09-27, Maz — lifecycle-first ownership split, inner-out, ADR + scratch programme not an OpenSpec change; next: scouting pass on the three unplaced items + ADR draft for review, then unit by unit `ready-for-agent`; the ratchet test (unit 0) is loop-able now) — was: ready-for-human (triaged 2026-09-13)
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

## 2026-09-29 — unit 0.5 placements scout

Read against the working copy at 4d9f7442 (docs only; nothing run beyond reading). Line numbers are `resolver/src/`.

### (a) The null-audio flag: neither a routing peer nor Episode state. It is the Spawn *kind*

- **Writers:** `startPlaybackBody` only. It sets the flag when the effective audio-out is `null` (`spawnPlayback.ts:195-209`), clears it on every real spawn (`spawnPlayback.ts:211`), and `stopPlaybackBody` clears it (`playback.ts:234-238`).
- **Readers:** `pausePlaybackBody` / `unpausePlaybackBody` (`pauseResume.ts:23,52`) and `stopPlaybackBody` (`playback.ts:234`). Nothing else reads it. `zone.ts` and `volume.ts` never read it, so it is **not routing state**.
- **Input:** the effective audio-out is `audioOut || getAudioOut()` (`spawnPlayback.ts:190`). Every production caller passes nothing or `getAudioOut()` (`playRoute.ts:129,144,167`, `watchdogRespawn.ts:103`, `liveShimReopen.ts:88,130,189`, `spawnPlayback.ts:125`). So in production the flag means "the process config is `RADIOBOX_AUDIO_OUT=null` and something is playing".
- **What it really is:** a stand-in for "the current Spawn has no process". The null branch fakes a Spawn inline: it jumps straight to `playing` with no mpv (`spawnPlayback.ts:198-207`). The readers are exactly the operations that would otherwise talk to mpv.
- **Placement:** the config value (`validatedAudioOut`, `playback.ts:115,129-138`) is Player config, which the table already lists. The flag itself goes away once a Spawn has a null implementation (a `NullSpawn`). That makes the null path the production sibling of the test fake mpv.
- **Contradiction with the table:** the table puts "the null-audio flag" outside the knot as a routing peer of Player. The code says it belongs inside, as a Spawn variant. Unit 1 below takes it.

### (b) Live-shim reopen attempts: Episode, as the table says, but there is no "attempts" state. There is an in-flight guard, and it is one of three that cannot see each other

- **The only state:** `liveShimReopenInFlight: boolean` (`liveShimReopen.ts:34`). There is no attempt counter.
- **How "retry once" works today:** the proactive `auto_swap` gives up quietly when the HEAD probe fails, and the shim keeps playing (`liveShimReopen.ts:175-179`). The stream then reaches EOF, `handleEofReached` fires `watchdog_eof_retry` (`mpvEvents.ts:170-181`), and that commit is unconditional. Its failure surfaces as `error` (`liveShimReopen.ts:192-198`). The "attempt" is carried by which path you are on, not by stored state.
- **Why it is not Spawn state:** the guard is set before the old mpv is killed and cleared after the new one is spawned (`liveShimReopen.ts:161,182-190,200`; the same shape at `:77-99` and `:117-153`). It has to outlive the Spawn it replaces, so it is **Episode-scoped**.
- **Design input for unit 2:** the Episode today has three separate "a Spawn replacement is in progress" markers:
  - `watchdogRespawnInFlight` (`watchdogRespawn.ts:34`)
  - `pendingBackoffRespawn` (`watchdogRespawn.ts:36`)
  - `liveShimReopenInFlight` (`liveShimReopen.ts:34`)

  The zone reroute has none at all. None of them checks the others: `handleTerminalDuringEpisode` checks only `watchdogRespawnInFlight` (`watchdogRespawn.ts:158`), and `maybeTriggerLiveShimReopen` checks only its own flag (`liveShimReopen.ts:37`). The Episode should own **one** replacement slot (in flight or booked), not three flags.
- **Second finding, which does touch the table:** Episode identity is not ContentRef identity. The shim↔master swaps replace the content ref partway through a listen: `startPlaybackBody(masterRef|shimRef)` leads to `setCurrentContentRefInternal` (`spawnPlayback.ts:193`). The stall ledger is keyed on `url`, so a swap silently ends a stall episode today (`watchdog.ts:133,237`; `watchdogRespawn.ts:93`). The table's Episode lifetime ("`/play` → `/stop` or content change") needs a sharper definition: **an Episode starts with a `/play` and ends with a `/stop` or the next `/play`**. The content ref, and its current URL, is a mutable field of the Episode. Swaps and zone reroutes are Spawn replacements inside one Episode.

### (c) Does pause intent survive a watchdog respawn today? No. It is Spawn state. And there is a pause bug the stall-recovery spec forbids

- **Pause intent is not stored anywhere.** A pause is IPC to the running mpv: `pause=true` plus `ao=null` (`pauseResume.ts:32-45`, `mpvArgs.ts:10-18`). `/state`'s `paused` is mpv's `pause` property mirrored back through `handlePauseChange` (`mpvEvents.ts:112-118`).
- **Every Spawn replacement drops it.** Every replacement goes through `startPlaybackBody`, which unconditionally writes `state: 'loading'` (`spawnPlayback.ts:230-238`) and builds args with no `--pause` (`mpvArgs.ts:98-150`). The new mpv's `idle-active=false` then moves the state to `playing` (`mpvEvents.ts:136-141`).
- **So:** playing/paused is **Spawn state today**. The table's Episode row lists "playing/paused intent" under "State it owns *today*", which is wrong. It is state the Episode has to *gain*. That is a behaviour change, so it belongs in unit 4 (the OpenSpec change), not in the refactor units. In units 1–3 it keeps its current form: an Episode-held `currentState` mirroring the Spawn's events.

Paths that replace the Spawn, and what each does to a paused stream:

| Path | Runs while paused? | Result |
|---|---|---|
| Watchdog stall tick | **No.** `transitionTo('paused')` stops the timer (`playback.ts:172-176`), and `evaluateWatchdogTick` returns `paused` (`watchdog.ts:130`). | safe |
| Booked backoff respawn (`watchdogRespawn.ts:180-183`) | Fires whatever the state. The `requireOpenEpisode` check looks only at the episode and ref (`:91-94`). A `/pause` during its `loading` is a no-op (`pauseResume.ts:32`). | **plays**: known bug, `bbc-live-stall-recovery/04` |
| **Terminal event while paused inside an open stall episode:** mpv exit (`spawnPlayback.ts:157-159`, where `paused` passes the not-stopped/idle check), `idle-active=true` (`mpvEvents.ts:131-133`), or `eof-reached` (`mpvEvents.ts:164,184`) → `handleTerminalDuringEpisode` books a respawn and sets `loading` (`watchdogRespawn.ts:171-183`) | **Yes.** A pause deliberately leaves the stall episode open (`watchdog.ts:275-280`). | **plays**: NEW finding, below |
| Zone reroute: `setZone` (`zone.ts:295`) or `fallbackToKitchen` from the 5 s reachability poll (`zone.ts:315-320,479-483`) → `reroutePlaybackBody` (`spawnPlayback.ts:121-126`), which only checks that mpv is alive | **Yes.** `hasActiveContent` counts `paused` (`index.ts:163-166`). | **plays**: NEW finding, below |
| Live-shim `auto_swap` | **No.** Gated on `playing` (`liveShimReopen.ts:39`). | safe |
| Live-shim EOF retry (`mpvEvents.ts:164,177-178` accepts `paused`) | In theory yes, but a paused playhead does not reach EOF. | practically safe |
| User seek that swaps: `live_edge` (`liveShimReopen.ts:50-63`), or rewind on master (`seek.ts:144,161-162` → `liveShimReopen.ts:102-153`) | Yes. Gated only on not idle/stopped. | plays. Arguably intended ("rewind" means listen), but undecided |

**Finding c1: a pause inside an open stall episode does not stop retrying.** This is new and not reproduced; it comes from reading the code.

- **Spec:** `openspec/specs/live-radio/spec.md:195-200` ("A pause suspends retrying without resetting the episode… the watchdog does not evaluate **or respawn** while paused").
- **The path that breaks it:** the tick path honours that, but the terminal-event path does not. Scenario during an outage:
  1. The stream stalls. The watchdog respawns and the stall episode opens. It stays open until playback advances ≥ 0.5 s over two ticks (`watchdog.ts:155-160`).
  2. The user wakes the box, and the orchestrator `/pause`s it (`crates/radiobox-orchestrator/src/http/listening.rs:129`).
  3. The still-stalled mpv exits or goes idle during the listen window.
  4. `handleMpvExit` / `handleIdleChange` → `handleTerminalDuringEpisode` books a respawn.
  5. It fires up to 30 s later. `startPlaybackBody` starts the stream unpaused under the voice turn, and it stays playing after the turn.
- **Relation to 04:** same family, different entry (from `paused`, not from `loading`).
- **Red test:** in `tests/unit/watchdog.test.ts`, with an open `stallEpisode`, `__setPlaybackStateForTests('paused')`, `handleMpvExit(1)`. Then assert `__hasPendingBackoffRespawnForTests()` is false. Today it is true.
- **Proposed handling:** a table row in unit 4 ("terminal event while paused inside an episode"), alongside 04, not patched on the current shape. It only happens during an outage plus a wake.

**Finding c2: a zone reroute un-pauses.** This is new and not reproduced.

- **What happens:** a user-paused stream on the living room resumes, **playing, on the kitchen speaker**, when the 5 s poll finds the living room unreachable (`zone.ts:479-483` → `fallbackToKitchen` → `reroutePlaybackBody` → a fresh unpaused spawn). An explicit "switch to the kitchen/living room" while paused does the same. The speaker-zones spec says nothing about pause (`grep -i pause openspec/specs/speaker-zones/spec.md` finds nothing).
- **Constraint on any fix:** for a *voice* zone switch the orchestrator's wake pause is already in place, and coming back playing is what makes "play it in the living room" work today. A fix must tell the orchestrator's listen-window pause apart from a user pause. That is the same distinction the Spotify path already draws (`listening.rs`, the driftwatch auto-resume guard).
- **Placement:** unit 4 (the zone-change row), not a patch now.

**Side finding (minor, the same pattern for volume):**

- The duck bookkeeping `currentVolumePercent` / `preDuckVolumePercent` is process-scoped (`volume.ts:17-18`). mpv's actual volume resets to its default on every spawn, because `buildMpvArgs` passes no `--volume`.
- A watchdog respawn during a duck (a timer chime) therefore brings the stream back at full volume under the chime. The later restore is harmless.
- The table's "volume routing peer" holds for the duck *bookkeeping*. Re-applying it to a new Spawn is the Episode's job, just as pause should be. This belongs in unit 4 too.

**Spawn-exit note that constrains unit 1:**

- The `exit` listener is attached per child and never removed (`spawnPlayback.ts:253`). `killMpvInternal` adds a second listener rather than replacing it (`mpvProcess.ts:57`).
- So an *intentional* kill still reaches `handleMpvExit`. Inside an open stall episode it books a respawn, unless the watchdog's own guard is up. That is the zone-switch residual recorded in 04.
- A Spawn that knows its exit was requested is the natural fix. But using that knowledge changes behaviour, so **unit 1 must preserve the current behaviour and pin it with a characterisation test**. The fix is a unit 4 row.

### Naming clash (flag for the ADR)

"Episode" is already taken twice:

1. **BBC on-demand episode.** `CONTEXT.md:78-81` ("Episode selector"), the `episode-navigation` spec, `ContentRef.episodePid`, `EpisodeMemory` / `episodeMemoryHooks`. The last of these is the very heard-state peer the table names.
2. **Stall episode.** `live-radio/spec.md:168-197`, `latency-observability/spec.md:226-268`, `watchdog.ts:46` `StallEpisode` / `tracker.stallEpisode`.

The scope object would literally hold an `episodePid` and a `stallEpisode`. The name should change before the ADR is accepted.

- **Candidates:** **Playout** (a broadcast term, unused in the repo), *Tune-in*, *Listen*. *Listen* clashes with the orchestrator's listen window. *Session* clashes with the AirPlay / living-room session in `zone.ts`. *Programme* clashes with the BBC programme.
- **The other two names:** "Player" collides only loosely (the BBC web player, the Spotify/librespot player in `zone.ts:426`). "Spawn" is clean and matches the existing "respawn" vocabulary.
- **In ADR 0001:** it keeps "Episode" for continuity with this file and records the rename as its one open question.

### Net effect on the scope table

- **Null-audio flag:** moves from "peer" into Spawn, as a `NullSpawn`.
- **Live-shim reopen:** stays in Episode, but as part of a single replacement slot rather than an "attempts" counter.
- **Playing/paused intent:** does not exist today. It is Spawn state, mirrored into `currentState`. It becomes Episode state only in unit 4.
- **Episode lifetime:** redefined as `/play` → `/stop` or the next `/play`, with the content ref mutable inside it.
- **Everything else:** the scope design itself holds. Nothing in the code argues against Player ⊃ Episode ⊃ Spawn. Findings c1 and c2 are the kind of cross-Spawn state the Episode exists to own.

### Unit 1 — Spawn (draft, blocked on ADR acceptance)

> **Superseded 2026-09-29 (Maz review):** split into "Step 1 — test harness (draft)" and "Refactor unit A — Spawn (draft)" in the section "2026-09-29 — programme reordered (Maz review)" below. The detail here is kept as the reference those drafts point back to.

**Prerequisite:** `docs/adr/0001-resolver-playback-lifecycle-scopes.md` is Accepted, including the rename question. If the Episode scope is renamed, only prose in this spec changes; unit 1 creates no Episode type.

**Goal:** one object per mpv process. It owns everything that must die with that process. The unit is behaviour-preserving: every existing test stays green unchanged, except tests that used a seam this unit deletes, which are rewritten onto the fake mpv.

**Moves into `Spawn`**, a new module, suggested `resolver/src/mpvSpawn.ts`. It is constructed with `{ args, logTier, ipcSocketPath, observer }` and takes no `ContentRef`, so it never imports `playback.js`.

- **The child handle and kill logic:** `mpvProcess`, `killMpvInternal` / `killMpv`, `KILL_GRACE_MS`, `attachMpvOutputCapture` (`mpvProcess.ts`).
- **The IPC connection, per instance:** `connectIpc`, the socket, `ipcConnected`, the request-id counter and the pending-command ledger, `sendIpcCommand` / `getMpvProperty`, `subscribeToProperties` and its observe-id counter, `cleanupIpc` including the socket-file unlink (`mpvIpc.ts`). With the ledger per Spawn, a new process never inherits the old one's pending entries.
- **Message framing:** the partial-line buffer, `parseMpvMessages`, and the response routing (`settlePendingIpcResponse`) from `mpvEvents.ts`. The Spawn delivers typed events to its `observer`: `pause`, `idle-active`, `playback-time`, `duration`, `eof-reached`, `media-title`, `exit(code)`, `error(err)`, `start-timeout`.
- **The spawn options** (`lastSpawnOpts`, `lastSpawnStartSeconds`) and the **spawn-to-playing timer**. The timer is armed at construction and cleared when the Spawn dies. That makes `clearSpawnTimeout()` at the top of `startPlaybackBody` (`spawnPlayback.ts:179`) redundant by construction; it was the bbc-live-stall-recovery/03 fix. The dead `spawnStartTime` (`spawnPlayback.ts:54`, only ever assigned `null`) goes.
- **`NullSpawn`**, for `RADIOBOX_AUDIO_OUT=null`. It replaces `nullAudioPlaybackActive` and `setNullAudioPlaybackActive` (`playback.ts:97,109`). It must preserve what the null path does today:
  - pause, unpause and stop short-circuit as now (`pauseResume.ts:23,52`, `playback.ts:234-238`);
  - it looks "not running" everywhere the absent `mpvProcess` is checked today: volume `mpv_not_running`, reroute no-op, and seek IPC resolving as disconnected (`sendIpcCommand` returns, `getMpvProperty` gives `null`);
  - the state goes straight to `playing`.

**Stays outside the Spawn, deliberately:**

- **The reactions** (`handlePauseChange`, `handleIdleChange`, `handlePlaybackTimeChange`, `handleDurationChange`, `handleEofReached`, `handleMediaTitleChange`, `handleMpvExit`, and the spawn-timeout teardown through `playbackSerial`). They become the `observer` that `startPlaybackBody` passes in. They are Episode behaviour and stay in `mpvEvents.ts` / `spawnPlayback.ts`, importing `playback.js`, until unit 2.
- **The queue.** The Spawn never calls `playbackSerial` (ADR rule 3).
- **The current Spawn slot.** One module-level variable holds the current Spawn, written only by `startPlaybackBody` in `spawnPlayback.ts` and read through a `currentSpawn()` accessor. This replaces the four globals: `mpvProcess`, `ipcSocket` / `ipcConnected`, the message buffer, `lastSpawnOpts`. The free functions `sendIpcCommand`, `getMpvProperty`, `killMpvInternal` and `killMpv`, and the `ipcConnected` read in `watchdog.ts:322`, stay as thin delegates to `currentSpawn()`, with today's no-spawn semantics, so `seek`, `liveShimReopen`, `volume`, `pauseResume`, `watchdog*` and `playback` need no edits beyond imports. Delegates and slot both go in unit 2.
- **The signal handlers** (`mpvProcess.ts:153-171`) move unchanged next to the slot and read `currentSpawn()`. They stay import-time until unit 3.

**Must preserve, and pin with a characterisation test before moving anything:**

- **An intentional kill still delivers `exit`** to the observer, so `handleMpvExit` runs for it (`spawnPlayback.ts:253` today; this is the source of 04's zone-switch residual). Fixing that is a unit 4 table row, not a unit 1 side effect.
- **`startPlaybackBody` order is unchanged:** `onPlayStart`, kill the old Spawn, settle, set the content ref, the null branch, `loading`, construct the Spawn, connect and subscribe, swallow IPC connect failures.
- **Connect-retry timing is unchanged:** 10 × 200 ms.

**Socket path becomes Player config.** `IPC_SOCKET_PATH` (`mpvIpc.ts:10`) stays the default. A `initMpvIpcSocketPath(path)` initialiser (like `initAudioOut`) feeds both `buildMpvArgs` (`--input-ipc-server=`) and the Spawn. It lets the fake mpv run on a per-test temp path, since vitest runs files in parallel. It is config, not a `__*ForTests` export, and it folds into `Player.start()` in unit 3.

**Test surface: a fake mpv**, `resolver/tests/support/fakeMpv.ts`.

- It uses `vi.mock('node:child_process')` (the precedent is `tests/unit/spawnTimeoutAcrossPlays.test.ts:12-27`) to return a fake child that:
  - reads `--input-ipc-server=<path>` from its args and serves mpv's newline-JSON IPC on a real `net.Server` at that path;
  - records every command and answers `get_property` from a table the test sets;
  - lets the test emit `property-change` events;
  - exits on SIGTERM, or on demand with a code.
- This drives the **real** transport (`connectIpc`, framing, the ledger, timeouts), which has no direct test today.
- Required new tests:
  - framing across split chunks;
  - a response routed to its request id;
  - a command timing out and being dropped from the ledger;
  - a kill → `exit` delivered → socket file unlinked;
  - a replaced Spawn's timer and pending commands not touching its successor;
  - the intentional-kill-still-delivers-`exit` characterisation;
  - `NullSpawn`'s not-running semantics.
- Existing tests that used a deleted seam move onto the fake mpv and keep their assertions: `watchdog.test.ts`, `spawnTimeoutAcrossPlays.test.ts`, `seekPlaybackBody.test.ts`, `seekLiveEdge.test.ts`, `liveShimReopen.test.ts`, `duckZone.test.ts`.

**Seams that die (9), and the new pins:**

- `mpvProcess.ts`: `__setKillMpvForTests`, `__setMpvProcessForTests`
- `mpvIpc.ts`: `__setSendIpcCommandForTests`, `__setGetMpvPropertyForTests`
- `spawnPlayback.ts`: `__runSpawnTimeoutTeardownForTests` (the fake mpv never reports `idle-active=false`, and the test advances fake timers 15 s), `__lastSpawnOptsForTests` (assert on the fake child's recorded args)
- `mpvEvents.ts`: `__triggerHandlePlaybackTimeChangeForTests`, `__triggerHandleDurationChangeForTests`, `__triggerHandleEofReachedForTests` (the fake mpv emits the property change)

After the unit:

- **`PINNED_TEST_SEAMS` 24 → 15.** Zero new seams. If a test genuinely cannot be moved, the ceiling is 16 with the reason in the commit message and the critic's sign-off.
- **`PINNED_PLAYBACK_IMPORTERS` 16 → 15.** `mpvProcess.ts`'s type-only `ContentRef` import goes because the Spawn takes args plus a log label. The new Spawn module adds no importer. `spawnPlayback.ts` and `mpvEvents.ts` still import it until unit 2.
- **Setters that die:** `setMpvProcessInternal`, `killMpvInternal` as a separately-exported no-queue variant (the delegate stays), and `setNullAudioPlaybackActive`. The setters `setCurrentStateInternal` and `setCurrentContentRefInternal` remain until unit 2.

**Commits, one module each:**

1. The fake mpv, plus the characterisation tests against today's code (green before any move).
2. `mpvProcess.ts` → Spawn.
3. The `mpvIpc.ts` transport → Spawn.
4. `mpvEvents.ts` framing → Spawn, with the reactions left as the observer.
5. `spawnPlayback.ts` builds the Spawn: timer and options on it, dead `spawnStartTime` dropped.
6. `NullSpawn`.

Each commit lowers the ratchet pins it earns.

**Out of scope:**

- the Episode object and any movement of `currentState` or `currentContentRef`;
- the watchdog, live-shim and zone modules beyond import lines;
- findings c1 and c2, 04, and duck re-apply (all unit 4);
- `zone.ts`;
- moving boot side effects;
- any change to `/state` or HTTP shapes;
- moving `ContentRef` out of `playback.ts`.

**Gate:**

1. opus-implementer.
2. adversarial-critic, lens: regression-robustness plus test-validity. In particular: is the fake mpv capable of seeing a defect, and is every deleted-seam test's assertion preserved?
3. If the critic rejects, abandon and retry once.
4. `make test-local`.
5. `make deploy-vm`, then an in-container version check, then `make test-all`. test-all drives already-deployed images.
6. A Pi deploy from a clean jj workspace off main, handed to Maz, who runs it.
7. About a week of real listening before unit 2 starts. Watch Loki for `resolver.mpv.respawn`, `playback_exited` and `playback_failed_to_start` rates against the week before.

## 2026-09-29 — programme reordered (Maz review)

> ADR 0001 accepted 2026-09-29 (Maz). The middle scope is now **Playout** (was "Episode"); this section uses the new name, the dated sections above keep the old one.

Maz reviewed ADR 0001. His principle: **make the testing surface clean before refactoring.** Fix the open behavioural bugs and record the desired behaviours as tests at the public surface, *then* refactor. The first ADR draft did the opposite: it deferred every behaviour change to unit 4, so units 1–3 would have preserved behaviour already known to be wrong.

The ADR is revised (`docs/adr/0001-resolver-playback-lifecycle-scopes.md`, still **Proposed**). The revision:

- rewrites Order and Progress measure;
- adds a Consequences section and two rejected options;
- makes rule 3 a queue shared with the peers, with Playout timers going through an injected event sink;
- defines the Playout lifetime;
- says where `ContentRef` goes, and that the Playout *reads* the duck level;
- uses the ratchet's 16 in the Context;
- says what the ratchet enforces;
- recommends **Playout**.

**Status stays ready-for-human until Maz accepts the revised ADR. Dispatch nothing.**

**New order:**

0. **Ratchet.** Done (22dbab42).
1. **Step 1 — test harness.** Draft below.
2. **Step 2 — behaviour fixes, one OpenSpec change on the current shape:** `openspec/changes/resolver-playback-pause-and-respawn-fixes/` (DRAFT; `openspec validate --strict` passes).
   - Rows: A `bbc-live-stall-recovery/04`; B c1; C duck lost on respawn; D intentional kill delivers `exit`; E one replacement slot (only if the collisions are real); F the stall ledger across a stream swap; G a zone reroute keeps pause (c2); H a seek while paused; I a seek out of `error`.
   - The open questions were decided by Maz on 2026-09-29; see rows F–I in the change's `proposal.md`.
   - Each row is red first at the public surface, and dropped if it won't go red. Pi deploy, then about a week of soak.
3. **Refactor units, behaviour-preserving.** The pass criterion is that the step-1/2 behaviour tests pass unchanged. Proposed soaks:
   - **A. Spawn**: 4 days. Draft below.
   - **B. Playout**: 4 days. It carries the Playout rename into code (names, comments, tests), and its first commit moves `ContentRef` to a leaf `contentRef.ts`.
   - **C. Player**: 2 days. Boot goes behind `start()`.
   - **D. `playoutStep(state, event) -> actions`**: 3 days. Pure refactor, **no longer an OpenSpec change**.

**What this supersedes:**

- In the 2026-09-27 decision: "the ONE OpenSpec change is unit 4" and "`bbc-live-stall-recovery/04` waits for unit 4".
- The per-unit week of soak.
- 04 now moves to step 2, row A. Its file and the dir README are updated.

**Corrections found while revising** (re-read against `resolver/src` at b9e5e57a):

- **The markers are not fully unconnected.**
  - `handleTerminalDuringEpisode` checks both watchdog markers (`watchdogRespawn.ts:158` in-flight, `:161` booked). The scout said it checks only the in-flight one, which is wrong.
  - What holds: neither watchdog marker sees `liveShimReopenInFlight`, the live-shim paths see neither, and the zone reroute has no marker. Row E is worded that way.
- **The stall ledger is not reset "only" in `startPlayback` / `stopPlayback`** (`playback.ts:195,224`). Those are the explicit resets. It also clears itself on advance (`watchdog.ts:159`) and on a URL change (`watchdog.ts:133,237`). After a give-up (`playback_stalled_repeatedly`) it lingers until the next `/play` or `/stop`.
- **A seek is still accepted from `error`** (`seek.ts:55,87,144` gate only on idle/stopped) and respawns the content. So the ADR keeps the Playout open on `error` through the refactor. Whether it should is open question 3 in the change. (Decided 2026-09-29: it stays open, and a seek out of `error` starts a fresh stall ledger; row I.)
- **Row D may be wider than a stall episode.** Reading suggests that outside a stall episode an intentional kill briefly writes `error / playback_exited` into `/state`, because the per-child `exit` fires while the state is still `playing`, before `loading`. Task 4.2 characterises this.
- **The ratchet cannot enforce "no seams in the new tests".** It counts `__*ForTests` *exports* in `src/`, not test imports. The gate has to grep the suite instead.
- **Test location:** `npm test` (= `test:offline`) runs only `tests/*.test.ts`, `tests/unit`, `tests/tiers` and contract. A new top-level test dir would silently not run in `make test-local`, so the suite goes under `tests/unit/`.

### Calendar and progress measure (moved from ADR 0001, 2026-09-29)

ADR 0001 now holds only what stays true while the decision does; the delivery plan lives here.
- **Calendar:** about three to four weeks end to end, most of it soak: step 2's week, then about 13 days across units A–D (4 + 4 + 2 + 3). Step 1 has no soak of its own; it ships with step 2.
- **Progress measure:** the ratchet fails if the seam or importer count goes up, and demands the pin be lowered when either goes down. Steps 1–2 must not raise it. Each refactor unit states its expected pins, re-derived after step 2. The step 1–2 behaviour suite stays byte-for-byte unchanged through units A–D.

### Step 1 — test harness (draft)

**Prerequisite:** ADR 0001 accepted, including the rename.

**Goal:** a fake mpv, plus a characterisation suite that drives playback only through its public surface. The later refactor units must leave this suite byte-for-byte unchanged. The step is test-only, plus one config initialiser. No behaviour change, and the ratchet pins stay at 24 / 16 (not raised).

- **Fake mpv** (`resolver/tests/support/fakeMpv.ts`): exactly as specified under "Test surface: a fake mpv" in the superseded unit 1 draft above. It drives the real transport (`connectIpc`, framing, the ledger, timeouts).
- **`initMpvIpcSocketPath(path)`**: as in the superseded draft ("Socket path becomes Player config"). It lands here so each test file gets its own socket (vitest runs files in parallel). It is config, not a seam.
- **Location:** `resolver/tests/unit/playback-behaviour/`, so `npm test` runs it. The gate checks `! grep -rn 'ForTests' resolver/tests/unit/playback-behaviour/ resolver/tests/support/fakeMpv.ts`.
- **Surface:** HTTP routes through `registerPlayRoute` / `registerSeekRoute` / `registerVolumeRoutes` (and the zone routes) with Fastify `inject`, and the Player's exported functions (`startPlayback`, `pausePlayback`, `unpausePlayback`, `stopPlayback`, `seekPlayback`, `duckPlayback`, `restorePlayback`, `getState`). Not `index.ts`, whose import-time side effects stay until unit C.
- **What it pins** (today's behaviour, to preserve):
  - `/play` → `loading` → `playing`, and the `/state` fields;
  - pause/unpause IPC; stop → `idle`; kill → socket file unlinked;
  - transport: framing across split chunks, a response routed by request id, a timed-out command dropped from the ledger, connect retry 10 × 200 ms;
  - the spawn-to-playing timeout → `playback_failed_to_start`, and a replaced spawn's timer not touching its successor (stall-recovery 03);
  - stall → respawn, the 5/10/20/30 s backoff, the ceiling → `playback_stalled_repeatedly`, and stop / fresh `/play` cancelling a booking (the `live-stall-backoff-retry` scenarios);
  - live-shim rewind swap, back-to-live, auto-swap and EOF retry;
  - a zone reroute resuming on-demand content at its position;
  - duck/restore percent math, and the `living_room` no-op;
  - the null-audio path (pause/unpause/stop short-circuit, volume `mpv_not_running`, reroute no-op, seek as disconnected);
  - a seek from `error`, and the ledger after a give-up (ADR, Playout lifetime).
- **What it must not pin:** behaviour that step 2 changes (rows A–D, F–H: in particular a paused stream coming back playing after a zone reroute or a swap seek, and the ledger ending on a resolver-initiated swap). Those are step 2's red tests. Row I and row F's user-seek half are step 2 guards of today's behaviour, so pinning them here is fine. The superseded draft's "intentional kill still delivers `exit`" characterisation is dropped here; it is row D.
- **Replacing the seam-based tests:** the suite covers the assertions of the tests that unit A's deleted seams would break (`watchdog.test.ts`, `spawnTimeoutAcrossPlays.test.ts`, `seekPlaybackBody.test.ts`, `seekLiveEdge.test.ts`, `liveShimReopen.test.ts`, `duckZone.test.ts`). Unit A can then delete those tests instead of rewriting them.
- **Commits:**
  1. The fake mpv, `initMpvIpcSocketPath`, and the transport tests.
  2. Then one characterisation file per area.
- **Gate:**
  1. opus-implementer.
  2. adversarial-critic, lens test-validity. Can the fake mpv see a defect? Mutation-check a few, for example break the framing or drop the connect retry, and the suite must go red.
  3. `make test-local`.
  4. `make deploy-vm` + `make test-all`.
  5. No Pi deploy of its own: it rides with step 2.

### Step 2 — behaviour fixes (OpenSpec draft)

`openspec/changes/resolver-playback-pause-and-respawn-fixes/` holds `proposal.md` (rows A–I, impact, rollout) and `tasks.md` (one group per row, each red-first).

Spec deltas, 2026-09-29, all rows decided:

- `live-radio` ADDED "A paused live-radio session stays silent through stall recovery" (rows A, B), "A resolver-initiated mpv replacement is not a failed recovery attempt" (row D), "A stall episode survives the resolver's own stream swaps and ends at a user seek" (row F) and "A seek out of `error` starts a fresh stall episode" (row I); MODIFIED "Live-radio playback recovers from mid-stream stalls without user intervention" (row F, one clause);
- `latency-observability` MODIFIED "Resolver stages" (row F, one clause);
- `audio-duck-on-wake` ADDED "A duck survives the resolver replacing mpv" (row C);
- `speaker-zones` ADDED "A zone reroute keeps a paused stream paused" (row G);
- `playback` ADDED "A stream swap keeps a paused session paused" and "A voice seek ends with playback playing" (row H).

Row E gains a delta only when red. New behaviour is in ADDED requirements. The two MODIFIED ones copy the full current requirement and change one clause, so the archive must be diffed against `openspec/specs/` afterwards (memory: `openspec-archive-cli-regresses-prose`).

### Refactor unit A — Spawn (draft)

**Prerequisites:** step 2 is archived and has soaked on the Pi.

**Unchanged from the superseded unit 1 draft above:**

- "Moves into `Spawn`";
- "Stays outside the Spawn";
- the `NullSpawn` semantics;
- the transitional single current-Spawn slot and its delegates (they go in unit B).

**What differs:**

- **Pass criterion:** the step-1 and step-2 behaviour suite passes unchanged. The seam-based tests step 1 covers are deleted. An assertion step 1 does not cover moves into the suite first, in a commit that only adds tests.
- **No intentional-kill characterisation.** After row D, the "exit was requested" marker row D added moves onto the Spawn, which is its natural owner. The other step-2 state stays module-level until unit B: the row A/B pause intent, the row C duck re-apply, and the row E slot.
- **Seams that die, and the pins** (**re-derive after step 2**; the fixes may shift the counts):
  - As drafted: the 9 seams listed above, so `PINNED_TEST_SEAMS` 24 → 15, with a ceiling of 16 given a reason and the critic's sign-off.
  - `PINNED_PLAYBACK_IMPORTERS` 16 → 15: `mpvProcess.ts`'s type-only `ContentRef` import. The `liveShim.ts` / `mpvArgs.ts` type-only imports go in unit B with the `ContentRef` move.
- **Commits:** old commits 2–6 (`mpvProcess` → Spawn; the `mpvIpc` transport; the `mpvEvents` framing; `spawnPlayback` builds the Spawn; `NullSpawn`). Old commit 1 is now step 1.
- **Out of scope:** as drafted, except that "c1, c2, 04, duck re-apply (unit 4)" now reads "the step-2 rows". Moving `ContentRef` is unit B.
- **Gate:** items 1–6 as drafted. Item 7 becomes **about 4 days** of real listening before unit B, not a week.

## 2026-09-30 — step 1 landed

**Files** (all under `resolver/`):
- `tests/support/fakeMpv.ts`, `initMpvIpcSocketPath`, `tests/unit/playback-behaviour/transport.test.ts` — harness (b924b118)
- `tests/unit/playback-behaviour/liveShim.test.ts` — liveshim (dec6d2e6)
- `tests/unit/playback-behaviour/core.test.ts` — core (3bdb3426)
- `tests/unit/playback-behaviour/stall.test.ts` — stall (551f347a)

**What each area pins:**
- **harness:** a fake mpv child plus IPC socket, driven through the public surface; transport framing tests. No `__*ForTests` seams, ratchet pins not raised.
- **liveshim:** shim → master swaps (live_edge, forward past the edge, auto swap after a HEAD probe, EOF retry), rewind swaps, the in-flight guard via EOF during a probe, and the final /state after each swap.
- **core:** start/stop/pause/resume/seek/duck through the HTTP routes and the Player's exports, with end states in /state.
- **stall:** the watchdog tick, stall respawn, the respawn ledger, and stop/duck queued behind a respawn (final states only).

**Deliberately NOT pinned (step 2 changes these, or they are unreachable through the public surface):**

*liveshim:*
- **Any swap started while paused** (rewind, live_edge, auto swap or EOF retry from `paused`): this is row H; step 2 keeps paused sessions paused.
- **The stall ledger across a resolver swap** (auto swap, EOF retry, live_edge or rewind swap): row F. No assertion touches the watchdog ledger or respawn state after a swap.
- **Transient /state during a swap:** the intentional SIGTERM delivers `exit` while the state is `playing`, which briefly writes error/playback_exited (spawnPlayback.ts:253). This is row D, so only the final state after the new child plays is asserted.
- **Collisions with a booked watchdog respawn** (row E) and stall-respawn interplay generally: every test stays under the 6 s stall threshold after `playing`.
- **The error from a failed auto-swap or EOF-retry commit** (liveShimReopen.ts:192-198, `playback_stalled_repeatedly`).
- **Repeated probing on each playback-time tick after a failed probe:** one tick, one probe asserted.
- **Cookie-header attach on BBC master URLs:** refs use cookieRequired:false, so Playwright is never reached.
- **The `internal: shim swap already in flight` answers** from shimToMasterInlineBody and swapMasterToShimAndSeekBody (racy to stage); the guard itself is pinned via the EOF-during-probe test.
- **Retiring-test assertions dropped as seam artefacts:** liveShimReopen.test.ts "flag resets after reopen" is covered behaviourally by later swaps working; the seekLiveEdge SIGTERM check is kept as child.signals == ['SIGTERM'].

*core:*
- Null-audio zone reroute being a no-op (reroutePlaybackBody is not on the step-1 surface).
- Transient /state while an intentional kill's exit is delivered (row D): stop pins only the end state.
- Pause from `loading` (row A).
- Duck across an mpv replacement or respawn (row C).
- A paused stream resuming as playing after a zone reroute, stall respawn or swap seek (rows A, B), a booked respawn playing after /pause, and the stall ledger ending on a resolver-initiated swap (rows F, G).

*stall:*
- Row A (/pause while a respawn is booked), row B (terminal events while paused), row C (duck surviving a respawn), row D (/state between the resolver's own kill and the next spawn), row E (booked respawn colliding with a tick respawn), row F (ledger across a resolver-initiated swap; seeks never used as queue holders in ledger-sensitive tests).
- The reason code a teardown passes to `transitionTo` (/state carries only code and message).
- performWatchdogRespawn's own in-flight guard (watchdogRespawn.ts:69) — unreachable without row E.
- The tick evaluator's `paused` branch (watchdog.ts:130) — timer stopped on every transition out of `playing`.
- The kill→exit-books-respawn residual.

**Escalated — did NOT land:**
- **zone** (`tests/unit/playback-behaviour/zone.test.ts`): critic finding (major) — it wires the reroute by importing `reroutePlaybackBody` from `src/spawnPlayback.js`, a knot module outside the declared step-1 surface (HTTP routes + Player exports + `init*`) that the refactor units rewrite (unit A commit 5). Needs a surface decision before it can land.
  - **Resolved 2026-09-30 (Maz): landed.** The index.ts composition-root wiring (`initZoneState({ rerouteContent: reroutePlaybackBody })`) lives in `resolver/tests/support/playerWiring.ts`. Behaviour files import only routes, `playback.js` exports, `init*` and `tests/support/`, and stay byte-for-byte through the refactor; the refactor units update the helper as they change index.ts. core.test.ts moved onto the helper too. Also fixed: liveShim now does a second swap after the auto swap and after `live_edge`, so each owning test sees a leaked in-flight flag by itself; core asserts no IPC at all for a `living_room` duck/restore. The zone timeline test holds the sidecar's session-start reply and asserts no respawn until it is released (mutation: a fire-and-forget `airplaySession('start')` goes red).
  - **Spec drift — fixed 2026-09-30 (Maz: "fix the specs to the code"):** split into `speaker-zones-bbc-zone-switch-respawns-mpv` and archived at once (`openspec/changes/archive/2026-09-30-…`); post-archive diff showed only this requirement changed. Was: main `speaker-zones` says a zone switch moves mpv "WITHOUT restarting" and mpv "SHALL NOT be killed", but the code has killed and respawned mpv on the new sink since 2026-06-09 (WirePlumber will not relocate a running mpv). zone.test.ts pins the kill+respawn. The change now carries a MODIFIED "Voice command selects the active content zone with live re-routing" delta that rewrites only the mpv clauses (see proposal.md, Impact).

**Minor critic notes:**
- The in-flight flag reset (old liveShimReopen Test 7) is only caught when a later test trips over the leaked module-level flag: dropping `liveShimReopenInFlight = false` in performLiveShimReopen's finally (liveShimReopen.ts:200) turns 9 later, unrelated tests red while the swapping test stays green; the same in shimToMasterInlineBody (liveShimReopen.ts:98) reds 14. Worth a direct "second swap after a swap" test.

**Gate:** `make test-all` EXIT=0 (green).

## 2026-09-30 — step 2 landed

OpenSpec change `resolver-playback-pause-and-respawn-fixes`. Nothing dropped, moved or escalated.

| Row | Outcome | Commit | Critic minors |
|---|---|---|---|
| row A | landed | c12e9094277b4f0648b4c3f8ae1d0efa3489699b | none |
| row B | landed | 9c48067d57529ea29d34bdc05efbd6a2e5bde34e | none |
| row C | landed | 3773b3568c804ce75a0a8dbbd99a176f1b774a29 | none |
| row D | landed | 44837b8c7e535d32d31434c0aec6aa76ed5796fd | none |
| row E | landed | 8d67b1585c9b0dbe22e8b1ca481ea4040c50fc69 | none |
| rows F+I | landed | 7638b1f8ef1747306810bb7e6c2c67a4880c539f | none |
| row G | landed | 312bb64ce9064536fef5a0231385dd25b10befc7 | none |
| row H (resolver) | landed | 1737ae9f05515cf23fc0d6e0905d8bc7c3079caa | none |
| row H (orchestrator) | landed | 0cb6a8277060cba38fd5fa94d53d4c5248b7cff5 | none |

Final gate: RED environment. Preflight all OK (VM ssh, podman machine, ASR :8645, Ollama 0.34.4 :11434). `make deploy-vm` EXIT=0, all 7 services healthy. In-container check: resolver `/app/dist/liveShimReopen.js` contains `PAUSED_LOAD_WAIT_MS` (row H); orchestrator `/usr/local/bin/radiobox` built 17:44 UTC, after 0cb6a827 (17:42 UTC). `openspec validate ... --strict` passed (10.4 ticked). `make test-all` EXIT=2: every local and VM e2e leg green except one live Tier-1 RSS case (podcast.integration.test.ts "in our time" → 422, ~1 s into the live feed resolve; the same POST by hand returned 200 right after). **Re-run of that leg against the same deployed VM: 9/9 green**, so 10.1–10.3 are ticked. New `contracts/resolver/seek/*` and `unpause/playing` fixtures (row H orchestrator) are generated cases pinning existing shapes, not a contract change. 10.5 (post-archive diff) and 10.6 (Pi deploy + soak, Maz) outstanding.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent (archive only)

### Decisions (Maz, option A)

1. **Archive step 2 now.** This is the loop-able unit below.
2. **Refactor unit A (Spawn) stays blocked** until both open changes that touched the same code
   are archived:
   - `live-rewind-lands-on-target`: task 4.3, the live rewind check, is Maz's;
   - `live-resume-where-paused`: task 3.4, the live pause/resume check, is Maz's.

   Then re-derive unit A's pins on that code and relabel unit A `ready-for-agent`. This is a
   short refinement, not a loop task.
3. **Units B–D are decided one at a time**, each after the previous unit's soak. They are not
   committed now.

### Facts checked 2026-11-11

- Step 2 has been on the Pi since 2026-09-30 (6 weeks against the planned 1-week soak). No
  `.scratch` issue blames it.
- Owed tasks in `openspec/changes/resolver-playback-pause-and-respawn-fixes/tasks.md`:
  - 10.5 (post-archive spec diff);
  - 10.6 (soak comparison; the Pi deploy itself is done).
- Since step 2, playback code changed in two places:
  - `af36c14e` (2026-11-03, live rewind): `liveShim.ts`, `liveShimReopen.ts`, `mpvArgs.ts`,
    `spawnPlayback.ts`, and the seam-based `tests/unit/seekLiveEdge.test.ts`;
  - `335e47da` (2026-11-10, live resume): `liveShimReopen.ts`, `pauseResume.ts`,
    `spawnPlayback.ts`.
- Ratchet pins are unchanged: `PINNED_TEST_SEAMS = 24`, `PINNED_PLAYBACK_IMPORTERS = 16`
  (`resolver/tests/unit/playbackSeamRatchet.test.ts:22-23`).

### Unit — close out step 2 (`resolver-playback-pause-and-respawn-fixes`)

1. **Soak comparison (10.6).** From Loki (query through the Pi; memory
   `loki-unreachable-from-laptop-query-via-pi`) or the span archive (DuckDB over
   `/Volumes/radiobox-logs/spans`), count per week for 3 weeks before 2026-09-30 and 3 weeks
   after:
   - `resolver.mpv.respawn`;
   - `playback_exited`;
   - `playback_failed_to_start`.

   Put the table and the query recipe in `tasks.md` beside 10.6. A rate that rose more than
   about 50 % week over week is a finding: stop, write it here, and don't archive.
   The live checks in 10.6 (wake during an outage, voice rewind, voice zone switch) count as
   done if the turn audit or Loki show successful real instances since 2026-09-30. Cite turn
   ids. Otherwise, leave them for Maz as a one-line `ready-for-human` note and archive anyway:
   six weeks of no complaints is the soak.
2. **Archive with `openspec archive`.** Then (10.5) diff `openspec/specs/live-radio/spec.md` and
   `openspec/specs/latency-observability/spec.md`, and any other spec the change touches,
   against their pre-archive state. Restore any newer prose the two MODIFIED requirements
   dropped (memory `openspec-archive-cli-regresses-prose`). Both later changes,
   `live-rewind-lands-on-target` and `live-resume-where-paused`, may have touched
   `live-radio`, so check against main **as it is today**, not as it was on 2026-09-30.
3. `openspec validate --all --strict` passes. `make test-local` is green: there are no code
   changes, but the spec text is checked by some tests.
4. Update this issue: tick "archive" and record the soak table, and update
   `bbc-live-stall-recovery/04`'s status line if it still says it is waiting on this archive.

### Next human steps

- Live checks: rewind (4.3) and resume (3.4), then archive both changes.
- Then ask for unit A's refinement: re-derive the pins on the archived code and refresh the
  "Refactor unit A — Spawn (draft)" section above.

## Comments — 2026-11-14 (scratch-loop measurement)

Loki is reachable via `ssh radiobox-pi` (NAS Loki 3.4.2 at http://192.168.1.9:3100, ready). A single query_range over the full 6 weeks is rejected (limit 30d1h), so I used 7-day instant queries evaluated at each week end, at 00:00 UTC. Command shape, with one run per pattern P in {resolver.mpv.respawn, playback_exited, playback_failed_to_start} and per end date E in {2026-09-16, 09-23, 09-30, 10-07, 10-14, 10-21}:

ssh radiobox-pi "curl -sG http://192.168.1.9:3100/loki/api/v1/query --data-urlencode 'query=sum(count_over_time({unit=\"radiobox-resolver.service\"} |= \"P\" [7d]))' --data-urlencode time=<epoch of E 00:00Z>"

I repeated this with `{unit=~"radiobox-.+"}` and `sum by (unit)` to cover every Radiobox unit. I also ran a 30-day regex sweep, `(?i)playback.?(exited|failed)|failed.to.start`, over all Radiobox units.

The DuckDB span archive at /Volumes/radiobox-logs is not mounted, so I did not use it. Nothing was written to the repo, and I touched no Pi or NAS state beyond read-only curl.

Week boundaries: the "before" weeks are 09-09 to 09-30 and the "after" weeks are 09-30 to 10-21. The deploy was 2026-09-30.

| Week (UTC) | Phase | resolver.mpv.respawn | playback_exited | playback_failed_to_start |
|---|---|---|---|---|
| 09-09 to 09-16 | before | 1 | 0 | 0 |
| 09-16 to 09-23 | before | 2 | 0 | 0 |
| 09-23 to 09-30 | before | 6 | 0 | 0 |
| **3-week total before** | | **9** | 0 | 0 |
| 09-30 to 10-07 | after | 0 | 0 | 0 |
| 10-07 to 10-14 | after | 3 | 0 | 0 |
| 10-14 to 10-21 | after | 1 | 0 | 0 |
| **3-week total after** | | **4** | 0 | 0 |

**Finding check.** No rate rose more than about 50% week over week after the deploy, so there is no stop-and-write finding and the archive is not blocked on this.
- Respawns fell from 9 to 4 across the three-week windows.
- The 1, 2, 6 climb is entirely before the deploy.
- The post-deploy sequence 0, 3, 1 is lower than the week before the deploy (6).
- The 0 to 3 step in the second week after is on a base of 0, from one incident (see below).

**`playback_exited` and `playback_failed_to_start`.** These counts are 0 in every week, in the resolver unit and in all `radiobox-.+` units. The 30-day regex sweep also returned nothing. These strings are error `reason` values in the resolver's HTTP responses (`resolver/src/spawnPlayback.ts`), not log text, so the Loki count cannot detect them. Zero means "not logged", not "did not happen". If a real count is wanted, it must come from orchestrator or turn-audit data.

**Respawn spans after the deploy** (`resolver.mpv.respawn`, `ok:true`, `reason:"stall"`):
- 2026-10-10 16:31:22Z, 16:31:33Z and 16:31:44Z. All three share turn_id 71158f55-4044-41a2-83c2-542bf7f93dc7 (`consecutive` 1, 2, 3, `stall_ms` ~6005, `last_playback_time` 1167). This is one stall incident with three respawns about 11 s apart. It accounts for 3 of the post-deploy total of 4.
- 2026-10-14 10:41:03Z, turn_id 67056735-1350-4dc8-873c-396aff92dec1 (`consecutive` 1, `stall_ms` 6006, `last_playback_time` 1382). This is the 4th post-deploy respawn, and it falls in the 10-14 to 10-21 week.

Both incidents show the respawn recovering successfully since the deploy. That is evidence for the 10-6 "successful real respawn" live check, with those turn ids to cite. I did not find evidence of the by-ear checks (wake during an outage, voice rewind, voice zone switch). Those should be left as a one-line `ready-for-human` note for Maz, and the archive can proceed.

Caveats: - Weekly counts come from Loki `count_over_time`. Every query returned success. The 7-day windows are aligned to 00:00 UTC.
- The resolver unit rotates container hostnames, as the differing `hostname` values show. Counting by `unit="radiobox-resolver.service"` is unaffected.
- The sample is tiny (0 to 6 events a week), so week-over-week percentages are noisy. The 1, 2, 6 sequence before the deploy looks like the same stall pattern the change was meant to fix.
- This run only did the measurement. I did not run the archive, the spec diffs, validation or test-local, and I wrote nothing into `tasks.md` or the issue.

Not cross-checked: the second measurer was blocked: Only partly measurable. resolver.mpv.respawn is measurable and gives a clean table. playback_exited and playback_failed_to_start cannot be measured from the Loki journal: they return 0 in every window, and I could not confirm they are ever logged there. They probably live in the span archive. That archive is the NAS /Volumes/radiobox-logs/spans path, which is not mounted on this Studio. The mount point /Volumes/radiobox-logs does not exist.

A follow-up range query meant to list the 153 `playback_` lines and the respawn lines returned nothing. I did not diagnose why, and the query used limit=1000 over 42 days, so a range or limit cap is possible.

I did not check the 10.6 live checks (by-ear rewind, zone switch, wake during an outage) against turn-audit or Loki. Turn ids are not cited. Per the decision, those would go to Maz as a one-line ready-for-human note.

No archive decision should rest on the two zero columns. To finish the measurement, mount the NAS span archive and count those two events with DuckDB.

## Comments — 2026-11-15 (Claude, after the run): step 2 archived

The loop classed this unit as a measurement and stopped after the table above. I finished it.

- **Soak:** no finding. Respawns per 3-week window: 9 before the deploy, 4 after, 0 in the latest
  (10-24 to 11-14). Failed `orch.resolve` spans: 0, 1, 0. The table and the query recipe are in
  the archived `tasks.md` beside 10.6.
- **`playback_exited` / `playback_failed_to_start`:** not countable from Loki. They are `reason`
  values in `/state` and HTTP error bodies, never log lines. The failed `orch.resolve` count is
  the nearest logged signal. The NAS span archive is not mounted on the Studio, so I did not use it.
- **Archive:** `openspec archive resolver-playback-pause-and-respawn-fixes` →
  `openspec/changes/archive/2026-11-15-resolver-playback-pause-and-respawn-fixes/`
  (9 requirements added, 2 modified, across `live-radio`, `latency-observability`, `playback`,
  `audio-duck-on-wake`, `speaker-zones`).
- **Spec diff (10.5):** nothing to restore. Both specs with MODIFIED requirements were last
  changed on 2026-09-28, before the deltas were written, and the archive removed only the three
  lines the change meant to replace (plus blank lines in the file headers).
- **Validation:** every change and every spec the archive touched passes `--strict`.
  `spec/resolver-packaging` fails `openspec validate --all --strict`; it was last changed on
  2026-09-30 and this archive did not touch it.
- **By-ear checks from 10.6, still Maz's:** a wake during an outage; a voice rewind and a voice
  zone switch during playback, both ending playing.
