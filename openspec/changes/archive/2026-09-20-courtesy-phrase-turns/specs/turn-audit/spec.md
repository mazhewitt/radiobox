## ADDED Requirements

### Requirement: Span-stamped courtesy turns are non_command

In addition to the transcript-based courtesy test in the turn taxonomy's `non_command` bucket, a turn whose `orch.recv` span carries `attrs.outcome = "courtesy"` SHALL be classified `non_command` (reason "courtesy phrase (orchestrator pre-claim)") before the text heuristic, the `misroute`/`skill-error` buckets and the ASR-divergence check are evaluated. This trusts the orchestrator's deterministic exact-match verdict for that turn; the transcript-based test remains for turns recorded before the pre-claim shipped.

#### Scenario: A courtesy outcome is a non-command even when the text heuristic misses

- **WHEN** a turn's `orch.recv` span is `ok=true` with `attrs.outcome = "courtesy"`
- **AND** the ground-truth transcript ("cheers") is not matched by the classifier's courtesy text heuristic
- **THEN** the turn is classified `non_command`
- **AND** it is not counted in any failure bucket
