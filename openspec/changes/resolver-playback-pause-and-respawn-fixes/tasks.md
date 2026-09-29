## 0. Prerequisites

- [ ] 0.1 ADR 0001 accepted (including the Playout rename), and this draft marker removed from `proposal.md`
- [ ] 0.2 Step 1 has landed: `resolver/tests/support/fakeMpv.ts`, `initMpvIpcSocketPath`, and the public-surface characterisation suite, with ratchet pins unchanged. Every red test below uses that harness: HTTP routes via `register*Route` + Fastify `inject`, or the Player's exported functions. They use fake timers and **no `__*ForTests` seam**. A row whose test will not go red is recorded under the row in `proposal.md` and dropped, together with its delta scenario

## 1. Row A — `/pause` during a booked backoff respawn (bbc-live-stall-recovery/04) [vm, Pi]

- [ ] 1.1 Red test. Steps:
  1. `/play` live radio; the fake mpv reaches `playing`.
  2. Stall until the watchdog respawns, which opens the stall episode.
  3. The fake mpv exits, and a backoff respawn is booked (`/state` is `loading`).
  4. `/pause`, then advance past the booking.

  Assert: `/pause` and `/state` report `paused`, and no new fake child runs unpaused. Then `/unpause`, and assert the same content plays without a new `/play`
- [ ] 1.2 Minimal fix: choose 04's option 1 (cancel the booking, respawn on unpause) or option 2 (spawn with `--pause`), and record the choice here. The stall episode's `consecutive` count and ceiling are kept
- [ ] 1.3 Update `.scratch/bbc-live-stall-recovery/04-…` with the result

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

## 6. Row F — stall ledger across a live-shim ↔ master swap [vm, Pi]

- [ ] 6.1 Maz decides whether the stall episode survives a same-station swap (recommended: yes). Record the decision in `proposal.md` and add the live-radio delta: MODIFIED "Retrying stops when…" wording, or an ADDED requirement
- [ ] 6.2 Red test for the decided behaviour (swap during an open episode, then a stall: `consecutive` continues or restarts as decided), then the minimal fix (ledger keyed on the session, not on `url`, if so decided)

## 7. Open questions (not tasks until Maz decides)

- [ ] 7.1 c2: a zone reroute un-pauses (needs the listen-window pause told apart from a user pause, which is cross-service)
- [ ] 7.2 A seek that swaps streams while paused: resume or stay paused?
- [ ] 7.3 Does `error` end the listening session (and refuse the seek from `error`)?

## 8. Verification

- [ ] 8.1 `cd resolver && npm run build && npm test`; `playbackSeamRatchet.test.ts` green, with pins not raised and no new `__*ForTests` export
- [ ] 8.2 `make test-local`, then `make deploy-vm` + an in-container version check + `make test-all`
- [ ] 8.3 `openspec validate resolver-playback-pause-and-respawn-fixes --strict`
- [ ] 8.4 Pi deploy from a clean jj workspace off main (handed to Maz), then about a week of soak. Compare `resolver.mpv.respawn`, `playback_exited` and `playback_failed_to_start` rates in Loki against the week before, and listen for a wake during an outage
