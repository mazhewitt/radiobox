> **DRAFT: ADR 0001 accepted 2026-09-29** (`docs/adr/0001-resolver-playback-lifecycle-scopes.md`). This is step 2 of the `architecture-debt-survey/07` programme. Do not apply it until step 1 (the fake-mpv test harness plus public-surface characterisation tests) has landed, and until Maz has answered the open questions below.

## Why

The resolver replaces its mpv process on several paths: the watchdog respawn, a booked backoff respawn, the live-shim swaps, seek swaps, and the zone reroute. Each of these starts the new mpv **playing, at full volume, as a fresh attempt**, whatever the old one was doing. Reading the code for ADR 0001 turned up a family of bugs where that default is wrong: a wake's pause, a chime's duck, or the resolver's own kill get lost across a replacement.

The principle (Maz, 2026-09-29) is to fix open behavioural bugs and record the desired behaviour as tests at the public surface **before** the lifecycle refactor. The refactor units can then use "behaviour tests unchanged" as their pass criterion. These fixes are minimal and land on the current shape. New module-level state is acceptable here; the refactor moves it later.

Sources:

- `.scratch/bbc-live-stall-recovery/04-wake-during-booked-respawn.md`
- `.scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md`, section "2026-09-29 — unit 0.5 placements scout" (findings c1, c2, the duck side finding, the Spawn-exit note, and the three replacement markers)

## What Changes

**Every row starts as a red test at the public surface:** HTTP routes or the Player's public functions, driven against the step-1 fake mpv, with no `__*ForTests` seam. Only then does it get a minimal fix. **If a row will not go red, its finding was wrong:** record that under the row in this file, and drop the row and any delta scenario that belongs to it. **If a row's minimal fix would be a tangle on the current code** (it needs new state threaded through several knot modules, a new `__*ForTests` seam, or a `playback.js` importer the ratchet would reject), it moves out of this change to the refactor unit that gives its state a home (ADR 0001, "Why this path" → Order); record the move under the row and take its delta scenarios with it. Rows E and F are the likeliest.

- **A. A `/pause` during a booked backoff respawn is honoured** (`bbc-live-stall-recovery/04`). Today:
  - `pausePlaybackBody` acts only from `playing` (`resolver/src/pauseResume.ts:32`). While a respawn is booked, the state is `loading`, and if the old mpv has already exited the pause returns `idle` (`:28-30`).
  - The booked respawn then fires (`watchdogRespawn.ts:180-183`) and plays unpaused under the voice turn.
  - The orchestrator sends `/unpause` at the end of the listen window from its own `ListenDucked` intent (`crates/radiobox-orchestrator/src/conversation.rs:425-430`), not from the resolver's answer. So a pause the resolver has recorded must be resumable from that `/unpause`. The `paused` flag returned to the satellite (`http/listening.rs`, `paused = envelope.state == "paused"`) is truthful only if `/pause` reports `paused`.
  - Desired: `/pause` reports `paused`, no audio starts while paused, and `/unpause` resumes the same content. The implementation choice between 04's options (cancel the booking and respawn on unpause, or spawn with `--pause`) is left to the fix.
- **B. A terminal event while paused inside an open stall episode does not restart audio** (finding c1, unreproduced).
  - Today: an mpv exit, `idle-active=true` or `eof-reached` while paused (`spawnPlayback.ts:157-159`, `mpvEvents.ts:131-133,164,184`) reaches `handleTerminalDuringEpisode`, which books a respawn that plays.
  - The live-radio spec already forbids this ("the watchdog does not evaluate or respawn while paused"). Only the tick path honours it.
- **C. A duck survives a Spawn replacement** (unreproduced).
  - Today: the duck bookkeeping is process-scoped (`volume.ts:17-18`), but `buildMpvArgs` passes no `--volume`. A respawn during a chime therefore brings mpv back at 100 % under the chime.
  - Desired: the replacement starts at the ducked level. The duck bookkeeping stays with `volume.ts`, and `/volume/restore` still ends the duck.
- **D. An intentional kill is not a failed attempt.**
  - Today: the per-child `exit` listener (`spawnPlayback.ts:253`) also fires for the resolver's own kill (`mpvProcess.ts:57` adds a second listener rather than replacing it). Inside an open stall episode, `handleMpvExit` then books a backoff respawn on top of the replacement (the zone-switch residual of 04, and the Known risk in the archived `live-stall-backoff-retry`).
  - Reading also suggests that outside a stall episode the same exit briefly writes `error / playback_exited` into `/state` before `loading`, because the exit fires while the state is still `playing`. The red test should pin down which of these actually happens.
- **E. One Spawn-replacement slot instead of three markers**, but only if the tests show the collisions are real behaviour.
  - The three markers are `watchdogRespawnInFlight` (`watchdogRespawn.ts:34`), `pendingBackoffRespawn` (`:36`) and `liveShimReopenInFlight` (`liveShimReopen.ts:34`).
  - The first two do see each other in `handleTerminalDuringEpisode` (`watchdogRespawn.ts:158,161`). Neither of them sees the live-shim marker, the live-shim paths see neither of them, and the zone reroute has no marker at all.
  - Candidate collisions: a live-shim swap or EOF retry while a backoff respawn is booked, or a zone reroute while one is in flight or booked.
  - No delta until one goes red. The user-facing symptom would be a double replacement: an extra gap, or a booked respawn killing a fresh swap.
- **F. The stall ledger across a live-shim ↔ master swap: decide, then test.**
  - Today: the ledger is keyed on `url` (`watchdog.ts:133,237`; the booked respawn checks it at `watchdogRespawn.ts:93`). So a swap silently ends the stall episode, which resets `consecutive` and the 10-minute ceiling.
  - Recommendation for Maz: the stall episode belongs to the listening session and survives a swap of the same station. Only the ends the spec already lists (advance, stop, a fresh `/play`) end it.
  - That would reword "or the content changes" in the live-radio scenario "Retrying stops when the content is no longer wanted or playback recovers", so **no delta until decided**.

### Open questions (recorded; they do not block step 1, and this change carries no delta for them)

- **c2: a zone reroute un-pauses** (unreproduced). `setZone` / `fallbackToKitchen` → `reroutePlaybackBody` (`spawnPlayback.ts:121-126`) respawns playing, including onto the kitchen speaker when the living room drops. A fix has to tell the orchestrator's listen-window pause (a voice "play it in the living room" relies on coming back playing) apart from a user pause. That is cross-service. Needs Maz.
- **A seek that swaps streams while paused** (`live_edge`, or rewind on master): should it resume? Arguably "rewind" means listen. Needs Maz.
- **Does `error` end the listening session?** Raised by the ADR 0001 revision, not by Maz's review. Today a seek is still accepted from `error` (`seek.ts:55,87,144`) and respawns the content, with any stall ledger intact. The refactor preserves this; changing it is a behaviour decision.

## Impact

- **Affected specs:**
  - `live-radio`: ADDED "A paused live-radio session stays silent through stall recovery" (rows A, B) and ADDED "A resolver-initiated mpv replacement is not a failed recovery attempt" (row D).
  - `audio-duck-on-wake`: ADDED "A duck survives the resolver replacing mpv" (row C).
  - ADDED rather than MODIFIED, so archiving cannot overwrite newer prose in the large stall-recovery requirement.
  - Rows E and F add deltas only once red or decided.
- **Affected code:** `resolver/src/pauseResume.ts`, `watchdogRespawn.ts`, `spawnPlayback.ts`, `mpvProcess.ts`, `mpvEvents.ts`, `volume.ts`, `mpvArgs.ts`, possibly `liveShimReopen.ts` (row E) and `watchdog.ts` (row F).
  - New state goes into modules that already import `playback.js`.
  - `playbackSeamRatchet.test.ts` pins (24 seams, 16 importers) must not rise.
- **Tiers and targets:** Tier 2 live radio (stall recovery, live-shim) and Tier 1/2 on-demand (respawns resume at position). Runs in the resolver container on the Pi (prod) and the Fusion VM (dev). No VPN dependency beyond live radio's existing one. No orchestrator change; `/state` shapes are unchanged.
- **Rollout:** `make test-local`, then `make deploy-vm` + an in-container version check + `make test-all`. After that, a Pi deploy from a clean jj workspace off main, handed to Maz, followed by **about a week of soak** before refactor unit A starts. Watch Loki for `resolver.mpv.respawn`, `playback_exited` and `playback_failed_to_start` rates against the week before.
