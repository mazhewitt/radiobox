# Stall watchdog respawns once into a still-dead network, then stops trying

Status: needs-triage
Reported: 2026-09-23
Reporter: Claude (from the 2026-09-23 Radio 4 incident, see README)

## What happened

At 18:47:45 the watchdog saw 6 s with no `playback-time` advance and respawned
mpv (`resolver.mpv.respawn consecutive:1`). The network was still bad: VPN
readiness timed out 8 s later. After that the log shows **nothing** from the
watchdog: no second respawn and no `playback_stalled_repeatedly` error. The
room stayed silent until mazda said "resume" 17 s later. Without that, nothing
shows it would ever have recovered.

## Why (resolver/src/watchdog.ts, watchdogRespawn.ts, spawnPlayback.ts)

1. **One shot per 30 s, then error.** `evaluateWatchdogTick` allows one respawn
   per URL per `WATCHDOG_RATE_LIMIT_MS` (30 s). A second stall inside that
   window becomes `error / playback_stalled_repeatedly`, which is terminal:
   nothing retries after that. A network blip longer than about 6 s + 30 s
   therefore always ends in permanent silence.
2. **Blind after respawn.** `startPlaybackBody` resets state to `loading` with
   `mediaTime` undefined. Once mpv reports `idle-active=false` the state goes
   to `playing`, but if the demuxer can't fetch a segment, `playback-time` never
   arrives. `evaluateWatchdogTick` returns `no-advance-yet` for as long as
   `playbackTime === null`, **with no time limit**, so the box reports
   `state:"playing"` while silent. `SPAWN_TO_PLAYING_TIMEOUT_MS` (15 s) only
   covers `loading → playing`, not "playing but never advanced".
   This is the most likely explanation for the silent 18:47:46 → 18:48:02
   window: no respawn or error span fired even though 16 s passed.
3. The respawn fires 6 s into the stall, before the network has had any chance
   to come back. The first retry is also the only retry.

## Wanted behaviour

- **Retry with backoff while the content is still wanted:** for live radio,
  keep retrying (for example 5 s, 10 s, 20 s, 30 s, then every 30 s) until
  playback advances again or the user stops or switches content. Give up only
  after a long ceiling, for example 10 minutes, and end in a visible
  `error`/stopped state.
- **Treat "playing but no playback-time within N s of (re)spawn" as a stall.**
  The `playbackTime === null` branch needs a wall-clock bound measured from
  entering `playing`.
- Each attempt keeps emitting `resolver.mpv.respawn` with a `consecutive`
  count, so Loki shows the recovery curve.
- On-demand content keeps its current resume-at-position behaviour (`resumeStartOpts`).

## Test surface

The watchdog's pure core is already set up for TDD: `evaluateWatchdogTick(obs,
tracker)` takes no I/O, so a respawn-schedule test is straightforward. Red cases:

- Stall, respawn, then a second stall within 30 s: today the result is
  `error`. Wanted: a respawn, delayed by the backoff.
- Respawn, then `playing` with `playbackTime:null` for longer than the bound:
  today the result is `no-advance-yet` forever. Wanted: a stall.

## Notes

- The respawn ledger is keyed by URL and "persists across sessions in real use".
  Check that a fresh `/play` of the same station resets the backoff.
- Interplay with `.scratch/bbc-live-stall-recovery/03` (feed choice on respawn):
  the respawn reuses the session's URL/feed. That's fine for this issue.
