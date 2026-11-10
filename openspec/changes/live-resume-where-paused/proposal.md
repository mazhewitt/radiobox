## Why

At 17:34 UTC on 2026-11-10 Maz said "pause" on live Radio 4, and 47 s later
"resume". Playback came back at the live edge: the 47 s broadcast during the
pause were skipped.

Prod trace (turns `c31700ec`, `869ea4c5`): the pause was a resolver `/pause`;
the resume was a fresh `POST /play` (`orch.resolve endpoint=/play`, 5.6 s),
never `/unpause`. That is what the `provider-named-resume` spec required: "BBC
live radio SHALL ALWAYS rejoin the live edge ... it SHALL NOT warm-unpause",
written 2026-06-06 (52c7e3e7) because an unpaused live stream then "played
briefly and EOF'd to silence".

Decision (Maz, 2026-11-10): **resume is live after a stop, where it was after
a pause.**

Measured on the dev VM, real mpv 0.40 (same as the Pi), real Radio 4 UK master
URL, the prod reconnect flags:

- BBC's `.norewind` live playlist holds 5 segments of 6.4 s: a 32 s window.
- A paused mpv keeps buffering the stream. Paused 75 s: the demuxer cache grew
  from 22 s to 92 s, the unpause continued from the paused position, and
  playback ran on 75 s behind live with a steady ~90 s buffer. No EOF.
- When the pause outlasts the buffer (forced with `--demuxer-max-bytes=2MiB`;
  the default 150 MiB is about an hour at 320 kbit/s), the unpause plays what
  was buffered and then ffmpeg skips the expired segments to live. No EOF, no
  silence.

So the June failure does not reproduce on today's stack, and a plain unpause is
exactly "where it was". The existing end-of-listen unpause after every wake has
relied on the same thing all along.

A resumed session is then behind live on the **master** URL, where "back to
live" answered "already live" and did nothing (the second half of the June
report). That has to rejoin for real.

## What Changes

- Orchestrator (`playback_ops::resume::resume_bbc`, live arm; shared by the
  bare `resume` and "resume the BBC"): the BBC still the current provider and
  resolver `/state` `paused` → `/unpause` in place. Anything else → fresh
  `/play` at the live edge, as before. That includes "resume the BBC" after
  Spotify has played: the switch leaves the radio paused by the wake, not by
  the user, and an unpause would replay it from when Spotify started. If the
  unpause does not answer `playing`/`paused` (a stall episode's held respawn
  answers `loading`, a dead mpv `idle`), fall back to the fresh `/play`, which
  also keeps "a voice resume resets the stall ledger" for those cases.
- Resolver: counts the time the current mpv has spent paused (`behindLiveS`,
  reset on every spawn). `/seek live_edge` on the master respawns the master at
  the live edge when that is 20 s or more (`swapped: true`, feed kept, a paused
  session stays paused); under 20 s it stays the no-op it was, so wake listen
  windows do not turn "back to live" into a respawn.
- No wire change: `/seek` and `/unpause` bodies are unchanged, no contract
  fixture moves.

## Not in this change

- "Rewind N" / "skip forward N" while behind live on the master still act as if
  the listener were at the live edge (a rewind of 30 s lands 30 s behind live;
  a skip forward says "already live"). In-buffer seeks work on mpv (measured:
  `seek +30 relative` and `seek -20 relative` both land in the cache), so this
  is fixable. Filed as `.scratch/live-resume-where-paused/01`.
- A pause longer than mpv's buffer (about an hour) resumes where it was, plays
  the buffered hour, then moves to live. Holding the delay beyond that needs a
  time-shifted playlist; a prototype (the `.norewind` window shifted back N
  segments, served live-shaped) played for 90 s at a fixed delay on the VM.
- The broadcast clock-time confirmation ("Resuming Radio 4 from four forty-four
  pm") stays deferred.

## Impact

- `crates/radiobox-orchestrator/src/playback_ops/resume.rs` (+ tests)
- `resolver/src/pauseResume.ts`, `spawnPlayback.ts`, `liveShimReopen.ts`
  (+ `tests/unit/playback-behaviour/behind-live-after-pause.test.ts`)
- Specs: `provider-named-resume`, `live-radio`
