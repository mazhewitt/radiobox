# Warm-up poke failures are invisible: `start_warmup` pipes pw-play's stderr and never reads or logs it

Status: ready-for-agent
Reported: 2026-10-01
Reporter: Claude (split from 02, "Next" step 3)
Severity: low. Observability only, but it decides one row of 02's decision table in prod.

## Problem

`satellite/src/warmup.py:87` spawns the poke with `stderr=subprocess.PIPE`.
`_reap_warmup` (`:34`) then only calls `proc.wait()`: the exit code and
stderr are thrown away. A poke that fails (PipeWire not ready, sink
missing, asset unreadable) still logs `warmup.started` and nothing else, so
"the poke never played" can't be told apart from "the gate didn't open".
Calling `wait()` with an unread PIPE also risks blocking if pw-play ever
writes more than a pipe buffer's worth of stderr.

## Fix

In `_reap_warmup`, use `proc.communicate()` instead of `wait()` and log one line
when the process ends:
- `warmup.ended rc=0 dur_ms=…` at INFO on the natural end
- `warmup.failed rc=<n> stderr=<last ~300 chars>` at WARNING on a non-zero rc,
  **unless** the process was killed on purpose (superseding wake in
  `start_warmup`, or `stop_warmup`). Those exits are expected. Mark the kill
  (e.g. a flag set under `_warmup_lock` before `kill()`) and log
  `warmup.superseded` at DEBUG/INFO rather than a failure.
Keep the existing slot-clearing semantics exactly as they are. The
`_warmup_started_ns` preservation for still-running pokes is load-bearing
(retry-amplification fix, see the comment in `start_warmup`).

## Tests (red first, `satellite/tests/`)

Use the real `subprocess` with a stub command, not a mocked Popen: e.g. patch
`audio_playback._pwplay_command` to return a tiny exported bash function or
`sh -c` script. Memory `macos-fresh-exec-stall-breaks-stub-tests` says not
to exec freshly written temp binaries.
- stub exits 0 → one `warmup.ended` record, no warning
- stub writes to stderr and exits 3 → `warmup.failed rc=3` carrying the stderr tail
- a superseding `start_warmup` kills a running stub → no `warmup.failed` (and
  `_warmup_started_ns` still preserved, which the existing tests pin; keep them green)

## Acceptance

`make test-local` green. After the next routine Pi deploy, every
`warmup.started` in the wakeword journal is followed by `warmup.ended`,
`warmup.failed` or `warmup.superseded`.
