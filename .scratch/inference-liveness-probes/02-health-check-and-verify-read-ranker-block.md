# Read the `ranker` block in health-check.sh and verify.yml

Status: done (implemented 2026-09-20; VM proof via the next `make deploy-vm` + `test-vm`, Pi proof on the next `verify-pi`)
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

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done.**
  `health-check.sh` `check_orchestrator` reads `ranker.status/last_probe_at/reason`;
  detail JSON always carries `ranker_status` + `ranker_last_probe_at`; `degraded`
  → orchestrator `degraded` (exit 1, never `failed`) with the reason in the
  message; `ok` → "(ranker ok, probed <ts>)"; `unknown`/missing block → healthy
  "(ranker probe not yet run)". Verification role: `Wait for the on-demand
  ranker probe to report` (`until` status != unknown, retries = (initial delay
  + 120 s)/10, Jinja evaluated live: 60→18, 300→42) + `Assert … status == 'ok'`
  with reason/last_probe_at/`ollama_base_url` and the Pi-vs-VM hint. Critic:
  block moved to the END of the role so an Ollama outage cannot hide the
  Piper/VPN/netns/relay/restart-storm/log-shipping results (Ansible stops at
  the first failed task); healthy message now names the probe (human mode
  prints only messages). Tests: `deploy/_lib/tests/test_ranker_health_surfaces.py`
  (9; six source the real script with `run_remote_root`/`systemctl_is_active`
  stubbed and run `check_orchestrator`; three textual on the role) — RED before
  (`'healthy' != 'degraded'`, missing `until`), GREEN after, mutation (delete
  the degraded branch) RED. deploy-lib discover EXIT=0 (227 tests);
  `ansible-playbook verify.yml --syntax-check` ok. Consequence to know: `make
  test-vm` / `verify-pi` now go red when the laptop / Studio Ollama is down —
  the intended detection, but a new environmental red. Known gap (critic): a
  probe that never leaves `unknown` fails with Ansible's generic retry message,
  not the assert's hint.
- 2026-09-21 (Claude, Pi deploy): the verification role's ranker wait + assert
  passed live on the Pi (`update-pi` recap failed=0); `/health.ranker` =
  `{status: ok, last_probe_at: 2026-09-21T01:14:29Z}` — the Studio Ollama is
  reachable from prod and the probe fired within the wait window.
