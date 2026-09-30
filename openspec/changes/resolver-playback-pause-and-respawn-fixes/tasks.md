## 0. Prerequisites

- [x] 0.1 ADR 0001 accepted (including the Playout rename), and this draft marker removed from `proposal.md`
- [x] 0.2 Step 1 has landed: `resolver/tests/support/fakeMpv.ts`, `initMpvIpcSocketPath`, and the public-surface characterisation suite, with ratchet pins unchanged. Every red test below uses that harness: HTTP routes via `register*Route` + Fastify `inject`, or the Player's exported functions. They use fake timers and **no `__*ForTests` seam**. A row whose test will not go red is recorded under the row in `proposal.md` and dropped, together with its delta scenario. Guards (6.2, 9.1) are the exception: they are expected green and must stay green (`proposal.md`, What Changes). The orchestrator tasks (7.4, 8.4) use a wiremock resolver
  - 2026-09-30: step 1 complete. The zone area landed on `resolver/tests/support/playerWiring.ts` (Maz: the index.ts composition-root wiring lives in tests/support; behaviour files stay byte-for-byte). Zone reroutes in rows D, E and G go through that helper.

## 1. Row A — `/pause` during a booked backoff respawn (bbc-live-stall-recovery/04) [vm, Pi]

- [x] 1.1 Red test. Steps:
  1. `/play` live radio; the fake mpv reaches `playing`.
  2. Stall until the watchdog respawns, which opens the stall episode.
  3. The fake mpv exits, and a backoff respawn is booked (`/state` is `loading`).
  4. `/pause`, then advance past the booking.

  Assert: `/pause` and `/state` report `paused`, and no new fake child runs unpaused. Then `/unpause`, and assert the same content plays without a new `/play`
  - 2026-09-30: `resolver/tests/unit/playback-behaviour/rowA-pause-during-booked-respawn.test.ts` (8 cases after the verification retry). Red before the fix: `/pause` answered `{ state: 'idle' }` (the old mpv had exited, `pauseResume.ts:28-30`); with the pause alone forced to `paused`, the booking still fired and spawned 3 more children while paused
  - 2026-09-30 retry (verification findings): three more cases, red first. `/stop` while held left `/state` at `paused` (red: `expected 'paused' to be 'idle'`). A rewind `/seek` while held left the booking in place, so the end-of-listen `/unpause` answered `loading` over the playing shim with the watchdog disarmed (red: `expected { state: 'loading', … } to match object { state: 'playing' }`), and the shim's exit was swallowed as a duplicate (red: `expected 'playing' not to be 'playing'`). A fourth case books through `eof-reached`, pauses, then lets the old mpv exit: green with the duplicate-terminal guard, red without it (`expected 'loading' to be 'paused'`)
- [x] 1.2 Minimal fix: choose 04's option 1 (cancel the booking, respawn on unpause) or option 2 (spawn with `--pause`), and record the choice here. The stall episode's `consecutive` count and ceiling are kept
  - **Chosen: option 1**, refined. `/pause` holds the booked respawn (`holdPendingBackoffRespawn`, `watchdogRespawn.ts`) and reports `paused`, so no mpv is spawned while paused. `/unpause` re-books it (`releaseHeldBackoffRespawn`) at its **original due time**, or at once if that time has passed, and answers `loading`. When it fires late, the episode's `lastRespawnMs` moves to the actual fire time, so the next step still counts from a respawn that really ran. It fires through the same `performWatchdogRespawn(…, { requireOpenEpisode: true })`, so the `consecutive` count (committed at booking) and the 10-minute ceiling (from the episode's first stall) are kept. `/stop` and a fresh `/play` drop a held booking (`cancelPendingBackoffRespawn`). A duplicate terminal signal while held is absorbed, as it is while booked. Option 2 was rejected: a `--pause` spawn passes through `loading → playing → paused` in `mpvEvents.ts` (the watchdog tick is armed in between), and while the pause lasts it keeps a live mpv (and its 15 s spawn timeout) running for nothing
  - Retry fixes, 2026-09-30: (1) any other spawn drops a held booking (`dropHeldBackoffRespawn()`, called from `startPlaybackBody` after the kill of the old mpv and before the new content ref is set). That covers a seek swap, the live-shim EOF retry and a zone reroute. Without it, the held respawn would replace the new stream on `/unpause`, and its duplicate-terminal guard would swallow the new mpv's exit. The pending (not held) booking across a swap is unchanged; that is row E's question. (2) `stopPlaybackBody` moves `/state` to `idle` when mpv has already exited, as its null-audio branch does. Before, a `/stop` during a booked respawn left `loading`, and during a held one it left `paused`, which the orchestrator warm-resumes (`playback_ops/resume.rs`)
  - **Pause intent (shared by rows B, G, H):** `pauseIntent` in `resolver/src/pauseResume.ts`, read through `isPauseIntended()`. **Set** by `pausePlaybackBody` when it accepts a pause: null audio, a held booking, or a pause IPC sent to a playing mpv. A `/pause` during a spawn's `loading` with no booking does not set it; that is row H's 8.3 to extend. **Cleared** by `unpausePlaybackBody` (every `/unpause`) and by `clearPauseIntent()` in the public `startPlayback` and `stopPlayback` wrappers (`playback.ts`, next to `resetWatchdogLedger`). It is never cleared in `startPlaybackBody`, because resolver-initiated replacements go through that body and must keep the intent. Row A does not read it; the held booking carries row A's own state. Its set and clear points are therefore not observable until the first reader lands. Row B's tests must cover `/unpause`, `/play` and `/stop` clearing it (on row A, verification mutations that removed those clears stayed green for this reason)
- [x] 1.3 Update `.scratch/bbc-live-stall-recovery/04-…` with the result

## 2. Row B — terminal event while paused inside an open stall episode (c1) [vm, Pi]

- [ ] 2.1 Red test, one case per terminal kind (mpv exit, `idle-active=true`, `eof-reached`). Steps: open a stall episode as in 1.1 and let the respawned stream reach `playing`, then `/pause`, then fire the terminal event and advance timers. Assert: no unpaused child, and `/state` stays `paused`. Then `/unpause` resumes the same content
- [ ] 2.2 Minimal fix in the terminal-event path (`handleTerminalDuringEpisode` or its callers), sharing row A's pause-intent state

## 3. Row C — duck lost on a Spawn replacement [vm, Pi]

- [ ] 3.1 Red test. Steps: `/play` on the kitchen zone, `/volume/duck`, stall so the watchdog respawns. Assert: the new fake child gets the ducked volume (from its args, or as its first `set_property volume`). Then `/volume/restore`, and assert the pre-duck level
- [ ] 3.2 Minimal fix: every resolver-initiated replacement re-applies the volume peer's ducked level, read from `volume.ts` (the bookkeeping does not move). A fresh `/play` is out of scope

## 4. Row D — intentional kill still delivers `exit` [vm, Pi]

- [ ] 4.1 Red test, inside an open stall episode: a zone switch (`/zone` to the other zone on the PipeWire path) replaces mpv. Assert: exactly one replacement, no booked backoff respawn afterwards, and `consecutive` unchanged
- [ ] 4.2 Characterise the same kill outside a stall episode: does `/state` pass through `error / playback_exited`? Record the answer in `proposal.md`. If it does, add a scenario to the row D delta before fixing
- [ ] 4.3 Minimal fix: the resolver's own kill marks the exit as requested, so `handleMpvExit` ignores it

## 5. Row E — one Spawn-replacement slot (only if real) [vm, Pi]

- [ ] 5.1 Red tests for the candidate collisions: a live-shim swap or EOF retry while a backoff respawn is booked; a zone reroute while a watchdog respawn is in flight or booked. Assert at most one replacement, and no replacement killing a fresher one
- [ ] 5.2 If none goes red, record that and drop the row. If any does, add a live-radio scenario for the observed symptom, then replace the markers that collide with one slot (booked or in flight)

## 6. Row F — stall ledger across a stream swap (decided 2026-09-29: resolver swaps keep it, user seeks reset it) [vm, Pi]

- [ ] 6.1 Red test, resolver swap keeps the ledger. Steps: `/play` live radio, `/seek` `relative_back_from_live` so mpv is on the shim, and open a stall episode there (at least two respawns). Drive the automatic shim → live swap (`(duration - time-pos)` under the threshold, master probe reachable), then stall the master stream. Assert: the next respawn's `consecutive` continues from the episode and waits the next backoff step, and the give-up still fires 10 minutes after the episode's *first* stall. Repeat with the EOF retry (`eof-reached` on the shim near its edge) in place of the automatic swap
- [ ] 6.2 Guard test, user seek resets the ledger (expected green today via the URL rule; must stay green through 6.3). Steps: open a stall episode, then `/seek` `live_edge` from the shim, and separately `relative_back_from_live` from master. Stall again. Assert `consecutive` 1 (an immediate respawn) and a fresh 10-minute ceiling. Add one in-stream user seek case (`relative_back_from_live` on the shim, no swap) and record what it shows; if a reset there looks wrong, raise it with Maz rather than narrowing the rule
- [ ] 6.3 Minimal fix: drop the URL-keyed episode end (`watchdog.ts:133`, `:237`) and the `episode.url` comparison in the booked respawn (`watchdogRespawn.ts:93`, keeping `currentContentRef !== ref`); reset the ledger in the `/seek` body on an accepted seek (`seekPlaybackBody`, `seek.ts:42`), never in `performLiveShimReopen`. Update the stale comment at `watchdog.ts:27-31` ("a content change ends the stall episode"). If this needs new state threaded through several knot modules, move the row to refactor unit B per the proposal and record it

## 7. Row G — a zone reroute keeps a paused stream paused (c2, decided 2026-09-29) [vm, Pi]

- [ ] 7.1 Red test, explicit switch. Steps: `/play` on-demand content on the kitchen zone (PipeWire path), let it reach `playing` at a known position, `/pause`, then `/zone` to `living_room` (fake sidecar reachable). Assert: the replacement fake child never runs unpaused, and `/state` reports `paused`. Then `/unpause`, and assert it plays on the living-room sink near the paused position without a new `/play`. Repeat for live radio
- [ ] 7.2 Red test, reachability fallback. Steps: play on `living_room`, `/pause`, then the sidecar reports the session dropped (`fallbackToKitchen`). Assert as in 7.1, on the kitchen sink
- [ ] 7.3 Minimal fix in `reroutePlaybackBody` (`spawnPlayback.ts:121-126`), sharing row A's pause-intent state
- [ ] 7.4 Orchestrator guard test (required; without it the resolver fix silently breaks voice zone switches). Steps: open a listen window while the intent is `Playing` (`start` gives `ListenDucked`), dispatch the zone skill against a wiremock resolver (`POST /output/zone` succeeds), then end the listen window. Assert: the intent is still `ListenDucked` after the dispatch, and the end of the listen window POSTs `/unpause` to the resolver. Citations checked 2026-09-29: `conversation.rs:425-430` (`Playing → ListenDucked`), `end_listen_inner` `conversation.rs:824` (resume check and unpause `:853-866`), `http/listening.rs:229`

## 8. Row H — a seek while paused (decided 2026-09-29: swaps keep pause; a voice seek resumes, in the orchestrator) [vm, Pi]

- [ ] 8.1 Resolver red test, swap seeks keep pause. Steps: live radio on master, `/pause`, `/seek` `relative_back_from_live`. Assert: the seek answers `ok` with `swapped: true` once the shim child has loaded paused, no child runs unpaused, and `/state` is `paused`. Then `/unpause` sent straight after the seek response, and assert the shim plays at the seek target. Repeat for `live_edge` from the shim, and for forward past the edge (`relative_within_buffer`)
- [ ] 8.2 Resolver red test, EOF retry while paused. Steps: on the shim near its edge, `/pause`, fire `eof-reached`. Assert: the swap to master keeps the session paused, and `/unpause` resumes it
- [ ] 8.3 Minimal resolver fix: the swap bodies in `liveShimReopen.ts` spawn the replacement with the session's pause intent (row A's state). A `/unpause` during the replacement's `loading` resumes it
- [ ] 8.4 Orchestrator red tests at the voice adapter layer (`skills/playback_control`), against a wiremock resolver and a stubbed Spotify client. For each BBC seek path, a successful seek is followed by a POST `/unpause` and the intent is `Playing`: `seek_relative` on-demand (`Seeked`, `ClampedBegin`, `ClampedEnd`), live rewind, live forward (`Seeked`, `SwappedToLive`), `back_to_live` (`swapped` true and false), and `restart` (on-demand and live). For Spotify, a successful voice seek is followed by a Spotify resume call and no resolver `/unpause`. A refused or failed seek (`NothingPlaying`, `RewindOutOfBuffer`, `AtLiveEdge`, a resolver or Spotify error) resumes nothing and leaves the intent unchanged. Include one listen-window case per provider: an in-stream voice seek during a listen window ends playing. Reading suggests it ends paused today; record the actual result in `proposal.md`, row H. Plus one MCP guard: an MCP seek through `http/playback` sends no `/unpause` and no Spotify resume, and leaves `UserStopped` alone (expected green today; must stay green)
- [ ] 8.5 Minimal orchestrator fix in the voice adapters (`skills/playback_control/seek.rs`, `back_to_live.rs`, `restart.rs`), not in `playback_ops`: after a successful seek, `note_provider_playing(<current provider>)` and then the provider-aware resume (`crate::http::attempt_implicit_unpause`, or a helper extracted from it so the listen window and the seek share one path). A failed resume is logged, not a failed turn. `playback_ops` and the MCP adapter stay unchanged
- [ ] 8.6 `cargo test -p radiobox-orchestrator` green, and the `contracts/resolver/` fixtures unchanged (`make test-contracts`)

## 9. Row I — a seek out of `error` starts a fresh stall ledger (decided 2026-09-29) [vm, Pi]

- [ ] 9.1 Guard test (expected green today via the URL rule; lands with row F and must stay green through 6.3). Steps: live radio on master, stall until the 10-minute give-up (`error` / `playback_stalled_repeatedly`), then `/seek` `relative_back_from_live`. Assert: the seek is accepted and respawns the content. Stall again, and assert `consecutive` 1, the full backoff and a fresh 10-minute ceiling (no immediate give-up). Repeat from the shim with `live_edge`
- [ ] 9.2 No separate fix: row F's `/seek` reset covers it. If 9.1 goes red after 6.3, the reset is in the wrong place
- [ ] 9.3 Record, without changing behaviour: an in-stream seek from `error` does not leave `error` (see `proposal.md`, row I). Characterise it in the step-1 suite's "seek from `error`" test if that test does not already pin it

## 10. Verification

- [ ] 10.1 `cd resolver && npm run build && npm test`; `playbackSeamRatchet.test.ts` green, with pins not raised and no new `__*ForTests` export
- [ ] 10.2 `cargo test -p radiobox-orchestrator` (rows G, H)
- [ ] 10.3 `make test-local`, then `make deploy-vm` + an in-container version check + `make test-all`
- [ ] 10.4 `openspec validate resolver-playback-pause-and-respawn-fixes --strict`
- [ ] 10.5 After `openspec archive`: diff `openspec/specs/live-radio/spec.md` and `openspec/specs/latency-observability/spec.md` against their pre-archive state and restore any newer prose the two MODIFIED requirements dropped
- [ ] 10.6 Pi deploy from a clean jj workspace off main, carrying both resolver and orchestrator (handed to Maz), then about a week of soak. Compare `resolver.mpv.respawn`, `playback_exited` and `playback_failed_to_start` rates in Loki against the week before. Listen for a wake during an outage, and try a voice rewind and a voice zone switch during playback: both end playing
