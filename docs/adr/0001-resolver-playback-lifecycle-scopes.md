---
status: proposed
date: 2026-09-29
---

# Resolver playback state is owned by three nested lifecycle scopes: Player ⊃ Episode ⊃ Spawn

## Context

The resolver's mpv playback is 13 modules in a mutual-import knot around `resolver/src/playback.ts`:

- they share module-level `let`s through `*Internal` setters;
- they carry 24 `__*ForTests` back doors;
- a no-reentrancy rule is kept alive only by comments.

The bugs it produces are lifecycle bugs: bookings that outlive what they were for, stale handles, and hand-written reset trios. Background and evidence: `.scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md`.

## Decision

We group playback state by **who creates, resets and destroys it**. Domain grouping comes second. A parent scope owns its children, so ending one tears down everything inside it without anyone calling a reset.

| Scope | Lifetime | Owns |
|---|---|---|
| **Player** | the resolver process | the serial queue, config (audio-out, device, IPC socket path), process signal handlers, boot |
| **Episode** | a `/play` until the `/stop` or the next `/play` | the content ref (mutable: live-shim ↔ master swaps and zone reroutes replace the Spawn *inside* one Episode), requested start/resume options, the stall-episode ledger and backoff, **one** Spawn-replacement slot (booked or in flight: today three separate flags), and, from unit 4, the playing/paused intent and the duck level to re-apply to a new Spawn |
| **Spawn** | one mpv process | the child handle, the IPC connection and pending-command ledger, the message buffer and property observers, the spawn options, the spawn-to-playing timer, output capture, exit delivery. A `NullSpawn` stands in for `RADIOBOX_AUDIO_OUT=null` (it replaces today's `nullAudioPlaybackActive` flag) |

Outside the knot, as peers of the Player: zone routing and the duck bookkeeping (`zone.ts`, `volume.ts`), and episode heard-state (`episodeMemoryHooks`).

**Rules**

1. **State lives in the scope that resets it.** If ending a Spawn must clear it, it is Spawn state. If it must survive a respawn, it is Episode state.
2. **Sibling modules never import `playback.js`.** They take the scope object they act on as a parameter. The route and boot modules keep importing the Player's public API. So the importer count will not reach zero, but no knot module will be in it.
3. **The Player feeds the Episode one event at a time through the serial queue.** This replaces the no-reentrancy comment (`playback.ts:89-91`, `serial.ts:13-15`). Scope methods never enter the queue. Anything arriving from outside enters it exactly once, at the Player: HTTP routes, timers, mpv events, the reachability poll.

**Placements confirmed by reading the code (2026-09-29):**

- **The null-audio flag is a Spawn kind.** It is not routing state: only the pause, unpause and stop paths read it.
- **Live-shim reopen state is Episode state.** It is an in-flight guard that spans the kill of the Spawn it replaces.
- **Playing/paused is Spawn state today.** It exists only as mpv's `pause` property, so every respawn, reroute or shim swap comes back playing. Moving it to the Episode is a behaviour change, so it lands in unit 4 and not in the refactor units.

**Order: inner-out, one scope per unit, one module per commit.** Each unit gets its own soak:

1. Spawn
2. Episode
3. Player (boot side effects go behind `start()`)
4. The Episode state machine `episodeStep(state, event) -> actions`. This is the one OpenSpec change, because it carries spec-visible behaviour: pause vs a booked respawn, pause across a reroute, resume position across respawns.

Each of units 1–3 is behaviour-preserving. Between units: `make test-all`, a Pi deploy, and about a week of listening.

**Progress measure:** `resolver/tests/unit/playbackSeamRatchet.test.ts` pins the `__*ForTests` seam count and the `playback.js` importer count. It fails if either goes up, and demands the pin be lowered when either goes down. Each unit states its expected new pins.

## Considered options

- **One `PlaybackSession` object.** Rejected: that is five state machines in one class, the airplay sidecar's shape (survey issue 10).
- **Grouping by domain** (transport / resilience / controls). Rejected: transport is Spawn-lived but resilience is Episode-lived. Each domain object would manage its own resets across Spawn boundaries, which is today's problem in a different coat.
- **Player first.** Rejected: it would wrap the existing globals in a facade and remove nothing. Spawn first yields a real object with a real constructor straight away.

## Open question (decide at acceptance)

**"Episode" collides with two existing terms:**

- the BBC on-demand *episode* (`CONTEXT.md` "Episode selector", `episode-navigation`, `episodePid`, `EpisodeMemory`);
- the watchdog's *stall episode* (`live-radio`, `latency-observability`, `watchdog.ts` `StallEpisode`).

The scope would contain both. Suggested replacement: **Playout**. Whatever is chosen gets a `CONTEXT.md` entry.
