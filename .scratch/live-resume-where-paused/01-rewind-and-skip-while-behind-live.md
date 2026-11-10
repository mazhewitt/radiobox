# Rewind / skip forward act as if at the live edge when behind live after a resume

Status: needs-triage
Priority: low
Reported: 2026-11-10
Reporter: claude (found while implementing `openspec/changes/live-resume-where-paused`)

## Symptom (by reading the code, not yet seen in prod)

After "pause" + "resume" on live radio the listener sits on BBC's master live
URL, the length of the pause behind live (say 10 minutes). Then:

- "go back 30 seconds" → `/seek relative_back_from_live position_s=30` →
  `swapMasterToShimAndSeekBody` places the shim 30 s behind **live**, which is
  9.5 minutes *ahead* of where the listener was.
- "skip forward 30 seconds" → `relative_within_buffer` on the master answers
  `at_live_edge` ("you're already live") and does nothing.

"Back to live" is fixed in the change itself. Short pauses (wake listen
windows) make the same error, but only by a few seconds.

## Facts for a fix

- The resolver knows the lag: `behindLiveS()` in `resolver/src/pauseResume.ts`.
- "Rewind N" and "restart the programme" both send `relative_back_from_live`
  (`playback_ops/seek_relative.rs::seek_bbc_live_rewind`, `restart.rs`), so the
  resolver cannot tell a listener-relative rewind from a live-relative one.
  The rewind should send `relative_within_buffer` with a negative delta (the
  resolver already accepts it), and that branch adds `behindLiveS()` on the
  master.
- In-buffer seeks work on a behind-live master (mpv 0.40, real Radio 4, VM,
  2026-11-10): after a 60 s pause, `seek 30 relative` moved time-pos 16 → 46
  and `seek -20 relative` moved it back ("using this range for in-cache
  seek"). `seek 500 relative` (past the buffer) was ignored. So forward by less
  than the lag can be an IPC seek (and `behindLiveMs` reduced); forward by the
  lag or more should rejoin live (`swapped_to_live`).

## Related, larger

A pause longer than mpv's buffer (150 MiB, about an hour at 320 kbit/s) plays
the buffered hour and then moves to live. Holding a delay for longer, or
keeping a rewound listener behind live when the VOD-shaped shim snapshot runs
out (today the auto-swap jumps them to the live edge, skipping the lag), needs
a time-shifted live playlist. Prototype result: BBC's `.norewind` window
(5 × 6.4 s) with every segment number and `MEDIA-SEQUENCE` shifted back N,
served live-shaped from the resolver, played for 90 s at a fixed delay with no
EOF and no respawn.
