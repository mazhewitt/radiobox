## 1. Turn audit

- [x] 1.1 Drop span-only turn_ids in `build_turn_records`, before the proximity join, and count them (`orphan_span_turn_ids`)
- [x] 1.2 `unobserved` class in `classify_turn`, checked first
- [x] 1.3 `unobserved` + `orphan_span_turn_ids` in `build_metrics`; `commands` excludes unobserved
- [x] 1.4 Report lists unobserved turns; `fetch_day_lines` docstring and warning name the backward query direction
- [ ] 1.5 Acceptance re-run of 2026-09-13 / 2026-09-06 with `--no-push-nas --no-push-metrics` (human, needs Loki)
