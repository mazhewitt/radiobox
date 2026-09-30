## Why

Verification had three overlapping surfaces: the Ansible verification role, `deploy/satellite/verify.sh`, and `health-check.sh`. Each one re-implemented the others' checks, and the copies had drifted apart. The kill-switch had two definitions, the wakeword "active" condition had three, and the ports and XVF detection method differed from surface to surface. A bare `make verify-pi` was also not really read-only: it started Radio 4, paused and stopped it, ducked playback, spoke aloud, restarted `radiobox-pipewire` via a synthetic udev event, and wrote a decoy mixer level. Decision: `.scratch/architecture-debt-survey/11-deploy-duplication.md`, unit 11-C, flag decisions of 2026-09-29.

## What Changes

- The verification role (`make verify-*`, `deploy/ansible/verify.yml`) owns every **state** check: unit active, endpoint status and body shape, rendered Quadlet/env files, container network and device config, bbc netns topology, and the XVF install and rate. `deploy/satellite/verify.sh`, which the role calls from the control machine, owns the **behaviour** probes plus the checks that need the control machine's vantage point (CDP and Piper not exposed on the LAN, orchestrator `/health` reachable over the LAN).
- Every probe with a side effect runs only under `RADIOBOX_VERIFY_INVASIVE=1`, alongside the existing Gluetun restart and fixture wake round-trip: `/play`, pause/stop, `/listening/start`, the Piper `/speak` smoke, the XVF synthetic replug and the XVF decoy mixer write. The role's own Pi `/speak` check is deleted.
- **BREAKING (verification only):** the following are deleted:
  - the root-netns egress-country probe, which asserted no value;
  - the one-time legacy-migration guards (handwritten units, the unprefixed Quadlet stack, `radiobox-vm-service`);
  - the Lima-only probes and every Lima skip branch.
- The kill-switch counts as on only when both `GLUETUN_FIREWALL=on` and `FIREWALL=on` are set. This applies on every surface, and the fallback to the bbc egress country is gone.
- The wakeword unit is required to be active only when `RADIOBOX_WAKE_ENABLED=true`.
- The test-all VM gate runs `ansible-playbook verify.yml -e verify_invasive=true --limit radiobox-vm` (= `make verify-vm-full`) instead of running `verify.sh` directly.

## Capabilities

### Modified Capabilities

- `pi-deployment`: bare `verify-pi` no longer plays, speaks, pauses, ducks, restarts units or writes mixer state. `/speak` moves to `verify-pi-full`.
- `tts-packaging`: Piper state probes run in the verify playbook. The `/speak` smoke and its latency require `RADIOBOX_VERIFY_INVASIVE=1`.
- `resolver-packaging`: resolver state probes run in the verify playbook. The playback-surface round trips require `RADIOBOX_VERIFY_INVASIVE=1`.
- `orchestrator-packaging`: the Quadlet and unit probes run in the verify playbook. The LAN `/health` probe stays in `verify.sh`.
- `network-isolation`: the namespace and kill-switch invariants run in the verify playbook. The egress requirement is replaced by one that judges UK eligibility from BBC's `userinfo` fields, with no root-netns country probe and no `ipinfo.io` fallback. The legacy `radiobox-vm-service` absence check is removed.

## Impact

- Code: `deploy/ansible/roles/verification/tasks/main.yml`, `deploy/satellite/verify.sh`, `deploy/satellite/health-check.sh` (kill-switch definition; wakeword disabled is informational), `deploy/test-all.sh`.
- Tests: `deploy/_lib/tests/test_verify_invasive_flag.py`, `test_verify_state_behaviour_split.py`, `test_verify_manifest.py`, `test_env_failure_preflight.py`.
- No HTTP contract change. `contracts/` is untouched.
