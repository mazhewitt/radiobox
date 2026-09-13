# Read the `ranker` block in health-check.sh and verify.yml

Status: ready-for-agent (hoisted 2026-09-13 from `ranker-liveness-probe` task 2.2)
Reported: 2026-07-28
Reporter: claude (ranker-liveness-probe design)

## What

`deploy/satellite/health-check.sh` and the post-deploy checks in
`deploy/ansible/verify.yml` read orchestrator `/health` but ignore the
`ranker` block (`grep -n ranker` on both files: nothing, checked 2026-09-13).
A deploy that leaves the ranker unreachable — wrong Ollama URL in the env
file, model not pulled — passes verification.

## Fix shape

- `health-check.sh`: print the `ranker.status` and `last_probe_at` alongside
  the other blocks; treat `degraded` as a WARN line, not a failure (the block
  is informational by spec — "A degraded ranker MUST NOT fail the orchestrator
  health response").
- `verify.yml`: after the orchestrator is up, wait up to
  `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS` + interval for `ranker.status`
  to leave `unknown`, then assert it is `ok`. On the VM (laptop Ollama) this
  proves the deploy-time wiring; on the Pi it proves the Studio is reachable.

Test surface: the deploy-lib text tests for `verify.yml` (precedent:
`deploy/_lib/tests/`), plus a `make test-vm` run.
