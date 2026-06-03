# Wakeword capture thread wedges into a 100%-CPU native spin under load

Status: ready-for-agent
Reported: 2026-05-31
Reporter: mazda
Epic: [[self-healing-unattended-operation]] (root-cause/prevent half; pairs with [[wakeword-frozen-loop-watchdog]] which recovers from it)

## Problem

The wakeword service stops detecting entirely — wake word "doesn't fire" —
and does **not** recover on its own. The process stays `active (running)`
under systemd the whole time, so it isn't obvious from service status.

Observed twice on the kitchen Pi on 2026-05-31, both times coincident with
loud Spotify playback. Stopping playback did **not** bring it back; only a
`systemctl restart radiobox-wakeword` recovered it.

## Mechanism (confirmed via live py-spy dump)

The PortAudio/ALSA capture feeder thread hard-wedges into a busy-loop and
never invokes the Python callback that feeds the frame queue. The detection
loop then starves forever.

Live dump of the hung process (host PID 2293):

- **MainThread** — blocked at `alsa_frames` `q.get()`
  ([wakeword.py:411](../../satellite/src/wakeword.py#L411)), waiting for
  frames that never arrive.
- **Capture feeder thread** — spinning at ~100% of one core in **native C
  code** (no Python frame across repeated samples; `wchan=0`, `syscall=running`
  — pure userspace spin, not blocked on I/O). It never calls `_callback`, so
  nothing is ever enqueued.

The [`sd.InputStream`](../../satellite/src/wakeword.py#L398-L407) has no
xrun-recovery or restart path. When the underlying capture stream faults, the
ALSA backend spins instead of recovering, and the stream is never torn
down/reopened — so the wedge is permanent until the process restarts.

## Why load triggers it

The XVF3800 is shared: `audio-tee` writes the AEC reference (playback) *into*
it while the wakeword reads the AEC'd mic *out* of it. Under loud playback,
`audio-tee` logs XVF xruns and a stream reopen (`reopen_events_xvf=1`, growing
`queue_depth_xvf`). That device-level fault desyncs PortAudio's capture read
and triggers the native spin. Both hangs on 2026-05-31 happened immediately
after an `aec.residual` log during loud audio (rms_db −39 / −45).

## Why this matters

This is a hard outage of the entire voice surface, not a degradation: once
wedged, no wake word works at any volume until someone SSHes in and restarts
the service. It defeats the whole hands-free premise of the kitchen rig.

## Relationship to other issues

Distinct from [../wakeword-high-volume-aec/](../wakeword-high-volume-aec/),
which is about the AEC *under-cancelling* (detection quality degrades as
volume rises). This issue is the capture thread *wedging* — a separate, harder
failure that ends in total silence and needs a process restart. They share a
trigger (loud playback through the shared XVF3800) and may share a root fault
in the XVF capture path.

## Proposed fix

Make the capture loop resilient instead of blocking forever:

1. Bound `q.get()` with a timeout in `alsa_frames`; if no frame arrives for
   ~N seconds, tear down and reopen the `sd.InputStream` (recover the device).
2. Act on the `status` overflow/xrun flag in `_callback` rather than only
   logging it.
3. Stopgap: a systemd watchdog that restarts `radiobox-wakeword` on a missed
   heartbeat — the periodic `aec.residual` log line (every 10 s) is a ready
   liveness signal.

Reproduce the stall in a test around `alsa_frames` before fixing (TDD).

## Evidence / repro notes

- py-spy was not installed; dumped by `pip install py-spy` inside the
  container, locating the binary, copying it to the host, and running
  `sudo py-spy dump --pid <host-pid>` as root (host root can ptrace the
  container process; the container itself has no `SYS_PTRACE` cap).
- Liveness signal: the `aec.residual rms_db=...` heartbeat (every 10 s) stops
  the instant the thread wedges. Both hangs: heartbeat went silent mid-cadence
  with no traceback.
- CPU signature: `utime+stime` advances ~200 jiffies/2 s (100% of one core)
  while the service emits nothing.
