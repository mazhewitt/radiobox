## 1. Implementation (unit 1)

- [x] 1.1 Failing tests first (`scripts/tests/test_pipewire_stall_probe.sh`): payload executed by dash, well-formed WAV, stall capture-then-fail-then-skip order on the real Z7/ZW6 wrappers, both timeout bounds, pw-dump expiry, transport failure, manifest gate
- [x] 1.2 `deploy/lib/pipewire_stall.sh`; PW0 wired into `deploy/satellite/verify.sh`

## 2. Unit 2 and proof

- [x] 2.1 VM-only self-heal in `deploy/test-all.sh` (`.scratch/vm-test-suite-gaps/03` unit 2)
- [ ] 2.2 VM drill: `podman pause radiobox-pipewire`, `make verify-vm` gives one named stall + diagnostics file (human)
- [ ] 2.3 Archive (diff `openspec/specs/` after archiving)
