## Why

On 2026-09-23 a Radio 4 session went silent for ~40 s until mazda said "resume": the stall watchdog respawned mpv once into a still-bad network and then did nothing more. It allows one respawn per URL per 30 s (a second stall becomes a terminal `playback_stalled_repeatedly` error), and a respawned mpv that reaches `playing` without ever reporting `playback-time` is invisible to it. Source: `.scratch/bbc-live-stall-recovery/01-watchdog-gives-up-after-one-respawn.md` (decided 2026-09-23, Maz: back off, 10 min ceiling, give up silently).

## What Changes

- The watchdog keeps respawning while a stall persists: the first respawn on stall detection (unchanged), later ones no earlier than 5 s, 10 s, 20 s, 30 s, then every 30 s after the previous respawn. **BREAKING** for the spec'd "one respawn per 30 s per URL, then error" rule.
- `playing` with no `playback-time` for 10 s after entering `playing` is a stall and feeds the same backoff.
- A stall episode ends when playback advances, the user stops or issues a fresh `/play` (same station included; a voice "resume" is `/pause` + `/play`), or the content changes.
- While a stall episode is open and under the ceiling, a respawned mpv that exits, reaches end of stream / idle, fails to reach `playing` within the 15 s spawn timeout, or whose respawn throws is one more failed attempt: the next respawn is booked at the next backoff step (state `loading` meanwhile) instead of `playback_exited` / `stopped` / `playback_failed_to_start` / `playback_respawn_failed`. With no open episode these outcomes are unchanged. A stop or fresh `/play` cancels a booked respawn.
- A pause suspends retrying but does not end the episode (the orchestrator pauses on every wake for the listen window).
- 10 min after the first stall of an episode the watchdog gives up: `/state` goes to `error` with `playback_stalled_repeatedly` (same shape as today, only later), and the `resolver.mpv.respawn` span carries a new `attrs.attempts`. No spoken notice.
- On-demand content keeps resume-at-position on every respawn.

## Known risk

- The 10 s no-`playback-time` bound also applies to a fresh start. A healthy but slow first start can be killed and respawned at 10 s (the incident's own resume `/play` sat right at 10 s before audio). The decided 10 s is kept; task 2.2 checks the `reason` distribution of `resolver.mpv.respawn` on fresh starts.
- A zone switch during an open stall episode kills and respawns mpv itself; that kill's exit can book a backoff respawn on top of it. The booked respawn is dropped if the episode ended or the content changed by the time it runs, but not if the rerouted stream has simply not advanced yet.

## Impact

- Affected specs: `live-radio` (MODIFIED "Live-radio playback recovers from mid-stream stalls without user intervention"), `latency-observability` (MODIFIED "Resolver stages").
- Not modified: `playback` "Auto-swap failure is retried once before surfacing as a stall" and `live-radio` "Auto-swap failure falls back to existing watchdog error path". The shim→master swap raises `playback_stalled_repeatedly` itself (`resolver/src/liveShimReopen.ts`), not through the watchdog, so their text stays true.
- Affected code: `resolver/src/watchdog.ts`, `resolver/src/watchdogRespawn.ts`, `resolver/src/playback.ts`, `resolver/src/spawnPlayback.ts`, `resolver/src/mpvEvents.ts`.
- No resolver contract fixture or orchestrator code keys on `playback_stalled_repeatedly`; the `/state` error shape is unchanged.
