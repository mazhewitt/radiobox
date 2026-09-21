## 1. Implementation

- [x] 1.1 `verify.sh`: `run_gluetun_restart_probes` / `run_wakeword_fixture_probe` wrappers, early PASS-skipped return unless `RADIOBOX_VERIFY_INVASIVE=1`; every other probe byte-identical
- [x] 1.2 Makefile `verify-pi-full` / `verify-vm-full`; plain targets documented read-only
- [x] 1.3 verification role passes `RADIOBOX_VERIFY_INVASIVE` from `verify_invasive` (default false)
- [x] 1.4 `deploy/fusion/deploy.sh` verify paths and `deploy/test-all.sh` VM gate run invasively
- [x] 1.5 deploy-lib tests: `test_verify_invasive_flag.py` (gate behaviour with stubs, wiring text tests); `test_journal_cursor_not_vacuum.py` INVASIVE guard retargeted

## 2. Spec

- [x] 2.1 MODIFIED `pi-deployment` operator-workflow requirement (this change dir)
- [ ] 2.2 Archive with `openspec archive verify-invasive-probes-opt-in` and diff `openspec/specs/` afterwards (memory `openspec-archive-cli-regresses-prose`)
