# "Rewind 30 seconds" on live radio snaps straight back to live

Status: promoted — implemented in openspec/changes/live-rewind-lands-on-target (2026-11-03; Maz chose the late swap for 02)
Reported: 2026-11-03
Reporter: adversarial critic on `openspec/changes/live-rewind-lands-on-target` (Claude)
Severity: low. Pre-existing, not yet seen in prod.

## Problem

The auto-swap to live fires when `(duration − time-pos) < REOPEN_THRESHOLD_S`
(45 s). A rewind from live of fewer than 45 s lands inside that band, so the
shim is swapped back to the master straight away. The listener hears a
TTS-covered gap and then live audio, not the rewind. The old seek-after-spawn
code did the same: `d − 30` is inside the band.

## Options

- Refuse small rewinds from live ("rewind at least a minute").
- Make the threshold relative: auto-swap only when playback has *advanced*
  into the band, not when it was placed there.
- Clamp the rewind to at least 45 s plus a margin, and report the real
  `rewound_s`.
