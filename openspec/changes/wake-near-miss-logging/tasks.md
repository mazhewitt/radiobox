## 1. Implementation

- [x] 1.1 Failing tests first (`satellite/tests/test_wakeword_near_miss.py`, `deploy/_lib/tests/test_satellite_defaults.py`): one span per episode with its peak, below-floor is silent, reaching the threshold is a fire and not a near-miss, floor 0 is off, patience still resets, rate limit, no turn_id, no clip/verifier/dispatch
- [x] 1.2 `_NearMissTracker` in `detect_loop.run_loop`; config knobs; Ansible group_vars and wakeword.env template

## 2. Gate and deploy

- [x] 2.1 `make test-local`, then `make test-all` — both EXIT=0 on the Studio 2026-11-11 after `make deploy-vm` (wakeword image `aa8d29b`; the VM's `wakeword.env` carries floor 0.2 / interval 30). No `wake.near_miss` span was seen on the VM: nothing spoke near its mic
- [ ] 2.2 `make update-pi` from a clean workspace (Maz)
- [ ] 2.3 Live: `wake.near_miss` spans appear in Loki with sensible peaks
- [ ] 2.4 Archive (diff `openspec/specs/` after archiving)
