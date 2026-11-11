## Why

At 16:45 UTC on 2026-11-03, "rewind 5 minutes" on live Radio 4 started playing
Woman's Hour. That's about 6 hours back, not 5 minutes.

Prod trace (turn `85cf05ec`): the resolver killed the master live stream and
spawned mpv on the live shim. It then waited 5 s for mpv to report the shim's
duration, so it could `seek <duration − 300> absolute`. The shim manifest took
2.1 s to serve and mpv fetched it twice, so the duration was not reported in
time. `resolver.mpv.master_to_shim_seek` ended `ok:false` after 6720 ms. The
error path left the shim playing with no seek. An unpositioned VOD-shaped shim
opens at its oldest point: 16:45 − 6 h = 10:45, Woman's Hour. Auto-swap to live
only fires near the snapshot's end, so it would have kept playing old audio.

The orchestrator then said "can't rewind that far on live radio".
`resolve::seek` reads any `ok:false` as out-of-buffer, so it misreported an
internal failure as a range limit.

Spec gaps: the `POST /seek` requirement says only "wait for `playing`, then
seek". It has no scenario for a slow or failed shim load. No requirement says
what the orchestrator should do with a non-buffer `ok:false`. The test
`liveShim.test.ts` "duration not reported" pinned the stranding behaviour as
correct.

Verified on the VM with real mpv v0.40 (the same version as the Pi) against
the real Radio 4 shim:

- `--start=-300` lands at `time-pos 21299.9 / duration 21600`.
- `--start=-30000` clamps to 0.
- With no `--start`, it opens at 0.

## What Changes

- Resolver: the master→shim rewind spawns the shim with `--start=-<position_s>`
  (new spawn option `startFromEndSeconds`). mpv positions itself whenever the
  manifest loads. The post-spawn seek IPC goes away, and so does the
  duration-or-fail race. The bounded duration wait now only sets the reported
  `rewound_s` (clamped when known, the requested value otherwise). A failed
  spawn still answers `ok:false kind:internal` and settles `/state`.
- Orchestrator: `resolve::seek` and `resolve::seek_relative` get a `Failed`
  outcome for any `ok:false` that is not `seek_out_of_buffer`.
  - `seek_relative` and `restart` map `Failed` to `ResolverSeekFailed`. The
    existing spoken errors are "Sorry, I couldn't seek right now." and "Sorry,
    I couldn't restart that.".
  - `back_to_live` keeps "Sorry, I couldn't get back to live.".
- Contract: a new `seek/internal-error` case, generated from the real route.

- Resolver: **a respawned shim keeps the listener's lag behind live**
  (`.scratch/archive/live-rewind-position-loss/01`). This covers a stall respawn and
  a zone reroute, paused or playing. Before, `resumeStartOpts` gave any
  `.m3u8` ref no `--start`, so a respawned shim reopened at its oldest point,
  ~6 h back: the same Woman's Hour symptom through another path. A respawn
  opens a new snapshot ending about now, so the target is
  `lag = (d − t) + seconds since the shim was spawned`, not `d − t`.
- Resolver: **late swap for short rewinds**
  (`.scratch/archive/live-rewind-position-loss/02`, decided by Maz 2026-11-03). The
  auto-swap end zone is `min(45, max(5, floor(placed_s / 4)))`. "Rewind 30
  seconds" used to land inside the 45 s zone and snap straight back to live.
  It now plays ~23 s of rewound audio first. Rewinds of 3 min or more are
  unchanged.

## Out of scope

The 2026-11-01 "bye, jarvis. rewind 10 minutes." turn was misrouted to
`cancel_timer` by the picker classifier. That's a separate routing issue.

## Risk

- `--start=-N` relies on mpv knowing the VOD shim's duration at open. The shim
  always carries `#EXT-X-PLAYLIST-TYPE:VOD` plus `#EXT-X-ENDLIST`, and this
  was proven on real mpv.
- If the shim never loads at all, the watchdog / spawn-to-playing teardown
  handles it as before.
