# A shim respawn (stall watchdog or zone switch) while rewound reopens ~6 h back

Status: promoted — implemented in openspec/changes/live-rewind-lands-on-target (2026-11-03; Maz chose the late swap for 02)
Reported: 2026-11-03
Reporter: adversarial critic on `openspec/changes/live-rewind-lands-on-target` (Claude)
Severity: high. Same symptom as the 2026-11-03 Woman's Hour incident, reached through a different path. Pre-existing.

## Problem

`live-rewind-lands-on-target` fixed the master→shim rewind swap: it now spawns
with `--start=-<position_s>`. Nothing positions a *later* respawn of the shim,
though:

- `resumeStartOpts` (`resolver/src/spawnPlayback.ts`) returns `{}` for any
  `isLiveRadioHls` ref. The shim ref is tier2 and its pathname ends `.m3u8`,
  so it counts.
- That covers the stall watchdog respawn (`watchdogRespawn.ts`) and the zone
  reroute (`reroutePlaybackBody`), paused or playing.

With no `--start`, the VOD-shaped shim opens at its oldest point, ~6 h behind
live. On a stall while rewound (the Pi's WiFi is marginal, see
pi-wifi-marginal-winerack), or on a room switch while rewound, the listener
jumps to e.g. Woman's Hour.

Tests pin the URL but not the position: `stall.test.ts` (rewind from error
then stall), `rowG-zone-reroute-keeps-pause.test.ts` (shim + paused).

## Design question (why this was not folded into the fix)

A respawn fetches a **new** snapshot whose end is about now, not the old
snapshot's end. Keep the listener's **lag behind live**, not `d − t`:

    lag = (d − t) + (now − time the current snapshot was opened)

then respawn with `startFromEndSeconds = lag`. While the shim is still
`loading` (no `t` yet), fall back to the last `startFromEndSeconds`, plus
elapsed time if paused.

## Fix sketch (TDD)

1. Failing tests: a stall respawn of the shim, and a zone reroute while
   rewound (playing and paused), each assert `--start=-<lag>` on the new
   shim.
2. Record the snapshot open time on the master→shim spawn. `resumeStartOpts`
   gives a live-shim ref `startFromEndSeconds = lag`.
3. Spec: extend playback "Resolver auto-swaps…" / the rows G and watchdog
   requirements so a respawned shim keeps the lag.
