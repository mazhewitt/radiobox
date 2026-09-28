# A wake while a backoff respawn is booked doesn't duck it: the respawn starts audio under the voice turn

Status: deferred (decided 2026-09-27, Maz, via architecture-debt-survey/07 — fixed as a table row of the Episode state machine, unit 4 of the resolver playback split (pause cancels a booked respawn); not patched on the current shape so as not to add another edge to the knot) — was: needs-triage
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
