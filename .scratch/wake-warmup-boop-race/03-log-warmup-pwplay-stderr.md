# Warm-up poke failures are invisible: `start_warmup` pipes pw-play's stderr and never reads or logs it

Status: ready-for-human (measured 2026-11-10: acceptance met in prod, 0 starts without an end line; archive 03 together with 02) — was: code landed 2026-10-01, Pi journal check after next routine deploy outstanding — was: ready-for-agent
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

## Comments

### 2026-10-01 (scratch-loop, opus-implementer + adversarial-critic)

Done in code. `_reap_warmup` (`satellite/src/warmup.py`) now uses
`communicate()` and logs exactly one line per poke end:
`warmup.ended rc=0 dur_ms=N` (INFO), `warmup.failed rc=N stderr=<last 300
chars>` (WARNING), or `warmup.superseded rc=N dur_ms=N` (INFO) when a
superseding wake or `stop_warmup` marked the process (`_radiobox_killed`,
set under `_warmup_lock` before `kill()`). Spawn time is kept on
`_radiobox_spawned_ns`. Slot-clearing and `_warmup_started_ns` preservation
are unchanged.

Tests: new `satellite/tests/test_warmup_end_logging.py` (real `sh -c`
subprocesses through a patched `audio_playback._pwplay_command`):
test_natural_end_logs_ended_at_info, test_nonzero_rc_logs_failed_with_stderr,
test_failed_stderr_is_tail_truncated,
test_superseded_kill_is_not_a_failure_and_keeps_clock,
test_stop_warmup_kill_is_not_a_failure. RED before the change, GREEN after.
4 mocks in `test_wakeword_warmup.py` switched from faking `wait()` to
`communicate()` + `returncode = 0` (fixtures only).

Mutation: dropping the kill mark in `start_warmup`, in `stop_warmup`, and
removing the 300-char tail limit each turned tests red. Gate:
`make test-local` exit 0.

Deferred (human): after the next routine Pi deploy, confirm every
`warmup.started` in the wakeword journal is followed by `warmup.ended`,
`warmup.failed` or `warmup.superseded`.


## Comments

### 2026-11-10 (scratch-loop measurement, from 02)

Method (read-only, Pi journal):

4. **Issue 03.** Read from the Pi journal: `journalctl -u radiobox-wakeword -g 'warmup\.(started|ended|failed|superseded)|starting detector|Started|Stopped|Main process exited'`. Each `warmup.started` was paired with its end line by matching `dur_ms` to the elapsed time.

## (3) Issue 03: does every warmup.started get an end line? (Pi journal, radiobox-wakeword)

| window | warmup.started | ended rc=0 | superseded rc=-9 | failed | starts with no end line |
|---|---|---|---|---|---|
| 2026-10-18 16:48Z deploy → 11-10 | 165 | 54 | 111 | 0 | **0** |
| 2026-10-12 10:00Z (journal start) → 11-10 18:04Z | 240 | 81 | 159 | 0 | **0** |

The wider window covers four container lifetimes: PIDs 2675909, 911626 (10-18 deploy), 3747232 (10-22 22:15Z) and 2043409 (11-01 21:57Z). Each start has exactly one end line whose dur_ms matches the elapsed time.
- Seven start/end pairs overlap: a superseding wake's `started` logs a few ms before the reaped process's `superseded` line.
- The unit restarts on 10-23 00:13 and 11-01 22:56/22:57 left no orphan start.
- Loki's daily counts agree: started = ended + superseded on every day.

**Issue 03's acceptance is met in prod.**

- **Journal coverage:** the Pi journal for this unit starts 2026-10-11 because of rotation. The 10-02 deploy that first shipped 03's code isn't covered, but three later deploys are.
