## 1. Orchestrator

- [x] 1.1 `EqConfig.unreachable_plays` from `RADIOBOX_A10_UNREACHABLE_PLAYS` (default 3, clamped ≥1)
- [x] 1.2 `A10State` counter + `apply_eq_recording`; one WARN at the threshold, debug after, INFO on recovery; skipped applies never record
- [x] 1.3 `/health.a10` block (`A10Health`), never affects overall status
- [x] 1.4 Tests: `tests/a10_reachability_health.rs` (unknown-is-reachable; N failures → one WARN + reachable=false, N+1 still one WARN, success resets; living_room zone sends zero EQ commands and records nothing) + `eq::tests::inactive_config_never_records_a_failure`

## 2. Operator surface

- [x] 2.1 `health-check.sh` prints `a10_reachable` and annotates the message without changing status; `deploy/_lib/tests/test_a10_health_surfaces.py`

## 3. Spec

- [x] 3.1 ADDED requirement in `specs/content-aware-eq/spec.md`
- [ ] 3.2 Archive with `openspec archive a10-reachability-signal`, then diff `openspec/specs/` (see memory `openspec-archive-cli-regresses-prose`)

## Deferred

- Live proof: power the A10 off, play three times, `curl :8080/health | jq .a10` shows `reachable:false` and exactly one WARN in the journal; power on, play once, `reachable:true`.
