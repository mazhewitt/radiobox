# A wake while a backoff respawn is booked doesn't duck it: the respawn starts audio under the voice turn

Status: done (2026-09-30 — fixed as row A of `resolver-playback-pause-and-respawn-fixes`, option 1; VM gate green and deployed to the Pi 2026-09-30; the by-ear "wake during an outage stays silent" check is part of that change's soak, task 10.6) — was: fixed 2026-09-30 (row A of `openspec/changes/resolver-playback-pause-and-respawn-fixes/`, option 1; not yet deployed, lands with the change's VM gate and Pi deploy) — was: deferred to step 2 of the architecture-debt-survey/07 programme (2026-09-29, Maz review of ADR 0001: fixed on the current shape as row A of the draft OpenSpec change `openspec/changes/resolver-playback-pause-and-respawn-fixes/`, red test at the public surface first; no longer waits for the refactor; starts once ADR 0001 is accepted and step 1's fake-mpv harness has landed) — was: deferred (decided 2026-09-27, Maz, via architecture-debt-survey/07 — fixed as a table row of the Episode state machine, unit 4 of the resolver playback split (pause cancels a booked respawn); not patched on the current shape so as not to add another edge to the knot) — was: needs-triage
Reported: 2026-09-24
Reporter: Claude (residual found while landing 01)

## What

Since `01` landed, a stall episode that hits a fast failure (mpv exit, spawn timeout, respawn throw) books the next respawn on a backoff timer. While the booking is pending, `/state` sits in `loading` for up to 30 s.

The orchestrator ducks on every wake with `/pause` (`crates/radiobox-orchestrator/src/http/listening.rs:129`). `pausePlaybackBody` only pauses from `playing` (`resolver/src/pauseResume.ts:32`), so the wake's `/pause` does nothing. When the booked respawn fires during the listen window, `startPlaybackBody` starts mpv at full volume under the user's command and the spoken reply. `/stop` does cancel the booking (01 tested this), but any other wake, "what's the weather" for example, gets talked over.

The same applies to a zone switch inside an open episode: the reroute's kill can book a respawn, and the booking is only dropped once the episode ends or the content changes. That is recorded in `openspec/changes/live-stall-backoff-retry/proposal.md` under Known risk.

## Options

1. `/pause` while a respawn is booked cancels the booking and marks the session paused. `/unpause` or `/play` then respawns immediately (resume-at-position as usual).
2. Keep the booking but spawn paused (`--pause`) when a pause arrived in between, and let the unpause un-pause it.

Only reachable during an outage + wake, so it is lower priority than the silence 01 fixed.

## Test surface

`resolver/tests/unit/watchdog.test.ts` already drives booked respawns with fake timers. Red case: book a respawn, `/pause`, fire the timer, and assert mpv is not playing unpaused.

## Comments

- 2026-09-29 (Claude, from Maz's review of ADR 0001): **04 moves to step 2 of the `architecture-debt-survey/07` programme and no longer waits for the refactor.** The programme is reordered: step 1 (test harness: fake mpv plus public-surface characterisation tests), then step 2 (behaviour fixes as one OpenSpec change on the current shape), then the behaviour-preserving refactor units.
  - 04 is **row A** of the draft change `openspec/changes/resolver-playback-pause-and-respawn-fixes/`. Its delta is the `live-radio` ADDED requirement "A paused live-radio session stays silent through stall recovery", scenario "A wake during a booked backoff respawn pauses it".
  - Option 1 vs 2 above stays the fix's choice (task 1.2).
  - **The red test changes surface.** It no longer goes in `watchdog.test.ts` with seams. It drives `/play` → stall → respawn → fake-mpv exit (booking) → `/pause` → advance timers through the HTTP routes against the step-1 fake mpv, and asserts `/pause` and `/state` report `paused` and no unpaused child runs.
  - **Cross-service note found while drafting.** The orchestrator sends `/unpause` at the end of the listen window from its own `ListenDucked` intent (`crates/radiobox-orchestrator/src/conversation.rs:425-430`), whatever the resolver answered. `/unpause` today acts only from `paused`. While a respawn is booked, `/pause` answers `loading`, or `idle` if the old mpv has already exited (`pauseResume.ts:28-30`). So the fix must leave the session in `paused`, so that the end-of-listen `/unpause` resumes it; holding the spawn back is not enough. That also makes the `paused` flag returned to the satellite (`http/listening.rs`) truthful.
  - The zone-switch residual in the paragraph above is **row D** of the same change.
- 2026-09-30 (Claude): **fixed as row A, option 1, not yet deployed.** Red first at the public surface: `resolver/tests/unit/playback-behaviour/rowA-pause-during-booked-respawn.test.ts`. Before the fix, `/pause` answered `idle` (the old mpv had exited). With the pause alone forced to `paused`, the booking still fired and spawned mpv while paused.
  - `/pause` now holds the booked respawn (`holdPendingBackoffRespawn`, `watchdogRespawn.ts`) and reports `paused`. No mpv is spawned while paused.
  - `/unpause` re-books it at its original due time, or at once if that has passed, and answers `loading`. The respawn keeps the episode's `consecutive` and 10-minute ceiling. A late fire moves the episode's last-respawn time to now, so the next backoff step counts from it.
  - `/stop` and a fresh `/play` drop the held booking.
  - The end-of-listen `/unpause` from the orchestrator therefore resumes the station, and the satellite's `paused` flag is truthful.
  - The session-level pause intent (`isPauseIntended()` in `pauseResume.ts`) is shared with rows B, G and H.
  - Residual, handed to row H (task 8.3): a `/pause` that lands after the booking has already fired, while the respawned mpv is still `loading`, still does nothing.
  - The zone-switch residual remains row D.
  - Verification retry (same day): any other spawn (a rewind or back-to-live seek swap, the live-shim EOF retry, a zone reroute) now drops a held booking. Before, the end-of-listen `/unpause` after a voice rewind left `/state` at `loading` with the watchdog disarmed, and the rewound mpv's exit was swallowed. A `/stop` while held now leaves `/state` at `idle`, not `paused`. Both are covered by red-first cases in the same test file.
