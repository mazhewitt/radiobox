# `make verify-pi` goes red on a quiet Pi: the span check only reads the last 2,000 journal lines

Status: needs-triage
Priority: low
Reported: 2026-11-13
Reporter: Claude (seen twice on 2026-11-13, before and after a Pi deploy)

## Symptom

`make verify-pi` failed with one task red and everything else green:

```
TASK [verification : Pi: orchestrator span pipeline has emitted radiobox.span/v1 entries]
cmd: journalctl -u radiobox-orchestrator.service -n 2000 --no-pager | grep -c 'radiobox.span/v1' || echo 0
stdout: "0\n0"
```

The orchestrator was healthy: active since the previous deploy, `NRestarts=0`, nine spans since
that deploy. Nobody had spoken to the Pi for about four hours.

## Cause

`deploy/ansible/roles/verification/tasks/main.yml:949-956`.

- The last 2,000 journal lines covered only about four hours (15:04-18:54 CET). 1,737 of them were
  `[health] check requested — 11.3 smoke marker`. With no turn in that window there is no span
  line, so the check fails. The span pipeline was fine.
- The same check failed again straight after `make update-pi`, and passed once one turn had run.
- Side defect: `grep -c` prints `0` and exits 1, so `|| echo 0` prints a second `0`. The task sees
  `"0\n0"`. `int` of that happens to be 0 here; it is still wrong.

## Why it matters

A deploy on a quiet evening, or the first verify after a deploy, reads as a failed deploy. It is
the same family as the false reds in `vm-test-suite-gaps`.

## Fix candidates (not decided)

- Read by time, not by line count: `journalctl --since` the unit's `ActiveEnterTimestamp`, or a
  fixed window such as 7 days, and filter with `-g 'radiobox.span/v1'`.
- Or make the check prove the pipeline by producing a span (for example a `/health` or
  `now_playing` call that emits one) and then look for it. That stays read-only.
- Fix the `|| echo 0` double print (`grep -c ... || true`).
- Separate question: the health-check marker is 87 % of the journal. Is it still needed at that
  level?

Tests: `deploy/_lib/tests/test_verify_state_behaviour_split.py` already runs role task bodies;
a case with a journal of only health lines belongs there.
