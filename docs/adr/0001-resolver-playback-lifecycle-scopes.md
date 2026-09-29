---
status: proposed
date: 2026-09-29
revised: 2026-09-29 (Maz review — programme reordered: test harness → behaviour fixes → refactor; restructured to the Trade-offs / Why this path format)
---

# Resolver playback state is owned by three nested lifecycle scopes: Player ⊃ Episode ⊃ Spawn

The resolver's mpv playback is a mutual-import knot around `resolver/src/playback.ts`: at 2026-09-29 the ratchet (`resolver/tests/unit/playbackSeamRatchet.test.ts`) pinned 16 modules importing `playback.js` and 24 `__*ForTests` back doors, and its bugs are lifecycle bugs (bookings that outlive what they were for, stale handles, hand-written reset trios; evidence in `.scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md`). We decided two things: **group playback state into three nested lifecycle scopes, Player ⊃ Episode ⊃ Spawn**, and **fix the known behaviour bugs against a public-surface test harness before refactoring into those scopes**.

## Trade-offs

### Grouping: how playback state is split

- **Lifecycle scopes: Player ⊃ Episode ⊃ Spawn (chosen).**
  - *Buys:* resets happen by construction. Ending a scope drops everything inside it, so the reset trios, `resetWatchdogLedger()` calls and stale-handle checks go away rather than being moved. Each scope can be built in a test with a fake mpv, so the back doors have nothing left to open.
  - *Costs:* a domain concern is spread across scopes: stall recovery is an Episode ledger plus Spawn exit events, not one module a reader can open. Every piece of state needs a placement call (rule 1), and some land awkwardly (the duck level lives with the volume peer and is only read). Three objects plus the Player's injection wiring and an event sink for timers.
- **Domain grouping: transport / resilience / controls.**
  - *Buys:* modules match how features are described, and it is the smallest move from today's file split.
  - *Costs:* transport is Spawn-lived, resilience is Episode-lived. Each domain object would manage its own resets across Spawn boundaries, which is today's problem in a different coat.
- **One `PlaybackSession` object.**
  - *Buys:* the simplest move. One constructor, and every setter and back door goes in one step.
  - *Costs:* five state machines in one class, the airplay sidecar's shape (survey issue 10). Resets stay hand-written, now inside one class.

### Order: when the behaviour bugs are fixed relative to the refactor

- **Fix first: test harness → behaviour fixes (one OpenSpec change) → behaviour-preserving refactor (chosen).**
  - *Buys:* the user-visible fixes reach the Pi in week one. The desired behaviour is pinned by tests at the public surface before any code moves, so "behaviour tests unchanged" is a usable pass criterion for every refactor unit. A finding that will not go red drops out as a wrong finding instead of being refactored around.
  - *Costs:* the fixes land on the knot and add temporary module-level state (pause intent, a requested-kill marker, a duck re-apply) that the refactor then moves. Some fixes are more awkward to write on the current shape. The harness has to reach everything through the public API and HTTP routes, with no seams, which is harder to build.
- **Refactor first, behaviour last** (this ADR's first draft).
  - *Buys:* each fix is written once, against clean scopes, with no temporary knot state.
  - *Costs:* the refactor units must preserve behaviour already known to be wrong. The characterisation tests pinning those bugs flip in the last unit, so "tests unchanged" cannot be the pass criterion. The bugs ship for another month.
- **State machine first, on the current shape.**
  - *Buys:* the whole behaviour table exists up front, and every fix is a row in it.
  - *Costs:* `episodeStep` would be written against the knot's globals and setters, then rewritten when the scopes land. It is one large behaviour change on the live audio path, with nothing to bisect across the soak.

## Why this path

### Grouping

The bugs are lifecycle bugs. State outlives the mpv process or the listen it belonged to, and each fix so far has added another hand-written reset. Grouping by who creates and destroys the state removes that class of bug structurally; the spread of stall recovery across two scopes is the price, and the Episode/Spawn boundary is exactly where those bugs live, so it is the right place for the seam.

**Would flip if** playback stopped being a child process that can die or hang on its own. An in-process player would have no Spawn, the split would collapse to two scopes, and domain grouping would compete again.

One long-lived mpv per resolver, with `loadfile` per play, does **not** flip it, because it still needs a new process when the old one dies or wedges, so a Spawn scope stays:
- mpv exits on its own mid-listen (`playback_exited`, `spawnPlayback.ts:160`);
- an mpv that never reaches playing is killed by the spawn-to-playing timeout (`spawnPlayback.ts:83-95`);
- a kill that SIGTERM does not finish is escalated to SIGKILL after `KILL_GRACE_MS` (`mpvProcess.ts:48-54`), so a wedged process is expected, not hypothetical.

It would make replacements rarer, not remove them. (Zone reroute is *not* evidence either way: it kill+respawns today because a PipeWire metadata retarget was verified not to move a running mpv, `zone.ts:508-515`, but mpv already changes its own output at runtime for pause, `mpvArgs.ts:10-28`, and a runtime `audio-device` switch is untested.)

### Order

Make the testing surface clean first, then fix the behaviour, then change the shape. The fixes are small and user-visible, so they are worth shipping before the refactor's weeks of soak, and pinning the intended behaviour first is what lets each refactor unit be judged by "tests unchanged". The temporary knot state is bounded: the ratchet stops the fixes adding a seam or an importer, and the Spawn and Episode units have a named home for each piece.

**Would flip, per fix:** a fix that would be a tangle on the current code moves after the refactor. If a row of the fix change cannot be fixed minimally without threading new state through several knot modules (new setters, a new seam, or an importer the ratchet would reject), that row moves to the refactor unit that gives its state a home. Row E (one replacement slot) and row F (the stall ledger across a stream swap) are the likeliest candidates. The order as a whole would flip only if most rows did.

## Decision in detail

We group playback state by **who creates, resets and destroys it**. Domain grouping comes second. A parent scope owns its children, so ending one tears down everything inside it without anyone calling a reset.

| Scope | Lifetime | Owns |
|---|---|---|
| **Player** | the resolver process | the serial queue, config (audio-out, device, IPC socket path), process signal handlers, boot, the last ended Episode's `/state` snapshot |
| **Episode** | see *Episode lifetime* below | the content ref (mutable: live-shim ↔ master swaps and zone reroutes replace the Spawn *inside* one Episode), requested start/resume options, the stall-episode ledger and backoff, **one** Spawn-replacement slot (booked or in flight), the playing/paused intent. It *reads* the volume peer's duck level to re-apply after a Spawn replacement; it does not own it |
| **Spawn** | one mpv process | the child handle, the IPC connection and pending-command ledger, the message buffer and property observers, the spawn options, the spawn-to-playing timer, output capture, exit delivery. A `NullSpawn` stands in for `RADIOBOX_AUDIO_OUT=null` (it replaces `nullAudioPlaybackActive`) |

Peers of the Player, outside the knot: zone routing (`zone.ts`), the duck bookkeeping (`volume.ts`), and episode heard-state (`episodeMemoryHooks`).

**Episode lifetime.** An Episode starts at a `/play`. It ends at `/stop`, at the next `/play`, or at a natural end (`stopped`, `mpvEvents.ts:134,186`); ending it drops its Spawn, stall ledger and replacement slot.

- An `error` does **not** end it in the refactor units: `playback_exited` (`spawnPlayback.ts:160`), `playback_failed_to_start` including a failed first start (`spawnPlayback.ts:94,257,268`), `playback_respawn_failed` (`watchdogRespawn.ts:112`), `playback_stalled_repeatedly`. The Spawn is gone, but the content ref and ledger stay, because a seek is still accepted from `error` today (`seek.ts:55,87,144` gate only on idle/stopped) and respawns that content. Whether `error` should end the Episode is a behaviour question, recorded as open in the fix change.
- Inside an open stall episode, exit / end / failed start / failed respawn are not terminal: they book a replacement (live-radio spec), and the Episode continues.
- The stall ledger's explicit reset stays at the Episode's start and `/stop` (`playback.ts:195,224`). It also clears itself on advance (`watchdog.ts:159`) and when the URL changes (`watchdog.ts:133,237`); the fix change decides whether the URL rule survives.

**Rules**

1. **State lives in the scope that resets it.** If ending a Spawn must clear it, it is Spawn state. If it must survive a respawn, it is Episode state. The duck level is neither: the chime ending resets it, so it stays with the volume peer, and the Episode only reads it.
2. **Sibling modules never import `playback.js`.** They take the scope object they act on as a parameter. The route and boot modules keep importing the Player's public API, so the importer count will not reach zero, but no knot module will be in it. `ContentRef` moves in the Episode unit to a leaf `resolver/src/contentRef.ts` that imports nothing. `playback.ts` re-exports it for the routes. That removes the type-only importers (`liveShim.ts`, `mpvArgs.ts`; `mpvProcess.ts` goes in the Spawn unit).
3. **One serial queue, owned by the Player and shared with its peers.** `serial.ts` stays a leaf module: that is what lets `zone.ts` enqueue (`zone.ts:264,316,379,443,450`) without an import cycle. The Player's reroute body reaches zone by injection (`index.ts:157-159`, `zone.ts:117-120`), and stays that way.
   - Anything arriving from outside enters the queue exactly once: HTTP routes, peer operations (zone switch, reachability fallback), mpv events, timers.
   - Scope methods (Episode, Spawn) never enter it. A body that needs another operation calls that operation's body.
   - **Episode-owned timers** (booked respawn, spawn-to-playing) do not call the queue. The Player constructs the Episode with an event sink. A timer calls the sink, and the Player enqueues the event. Once `episodeStep` exists, timers become actions (`arm-timer`) that the Player executes, and the sink goes.

**Enforcement.** The ratchet enforces rule 2 only, and only by count: it catches a new importer, not a swap of one importer for another. It also pins the seam count. Rules 1 and 3 are enforced by review until `episodeStep` exists. From then on, rule 3 holds by construction, because a pure step function cannot enqueue.

**Placements confirmed by reading the code (2026-09-29):**

- **The null-audio flag is a Spawn kind**, not routing state: only the pause, unpause and stop paths read it.
- **Live-shim reopen state is Episode state**: an in-flight guard that spans the kill of the Spawn it replaces.
- **Playing/paused is Spawn state today**: it exists only as mpv's `pause` property, so every respawn, reroute or shim swap comes back playing. Keeping it across a respawn is a behaviour change, so the fix change adds it on the current shape, and the Episode unit moves it in.

**Order.** Test harness, then the behaviour fixes (one OpenSpec change, `openspec/changes/resolver-playback-pause-and-respawn-fixes/`), then the refactor, inner-out: Spawn → Episode → Player → `episodeStep(state, event) -> actions`.
- Spawn first, because it yields a real object with a real constructor straight away; a Player-first unit would only wrap the existing globals in a facade and remove nothing.
- New behaviour tests reach playback only through the Player's public API and HTTP routes, never a `__*ForTests` seam, because the refactor deletes the seams.
- Every refactor unit preserves behaviour. Its pass criterion is that the harness and fix tests pass unchanged. `episodeStep` is extracted as a pure refactor, not a behaviour change.
- A fix that would be a tangle on the current code moves after the refactor unit that gives its state a home.
- Progress is measured by the ratchet's counts, which only go down, plus the behaviour suite staying unchanged.

The delivery plan (unit drafts, gates, soak per unit, expected pins, harness mechanics, calendar) lives in `.scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md`, "2026-09-29 — programme reordered (Maz review)".

## Consequences

- **Calendar.** A staged programme with a Pi soak after the fixes and after each refactor unit takes weeks, most of it soak. The user-visible fixes reach the Pi first rather than last. The estimate is in the issue.
- **Knot state added temporarily.** The fixes add module-level state on the current shape: pause intent, a requested-kill marker, a duck re-apply, and possibly the single replacement slot. The fixes must live in modules that already import `playback.js` and add no seam, or the ratchet fails. The Spawn and Episode units then move that state into its scope.
- **Transitional shape during the Spawn unit.** A single global current-Spawn slot, plus thin delegates (`sendIpcCommand`, `getMpvProperty`, `killMpv`, the `ipcConnected` read), stand in for four globals until the Episode unit.
- **Stall risk.** If the programme stops mid-way, the result is better than today but not coherent. The ratchet guarantees the counts only went down, and the behaviour suite exists. But after the Spawn unit alone there are three styles side by side: the knot, the Spawn object, and its global slot and delegates.

## Open questions (decide at acceptance)

**"Episode" collides with two existing terms:**

- the BBC on-demand *episode* (`CONTEXT.md` "Episode selector", `episode-navigation`, `episodePid`, `EpisodeMemory`);
- the watchdog's *stall episode* (`live-radio`, `latency-observability`, `watchdog.ts` `StallEpisode`).

The scope would contain both. **Recommendation: Playout**, a broadcast term unused in the repo. Rename at acceptance, before any unit prose uses the name, and add a `CONTEXT.md` entry. The fix change deliberately names no scope.
