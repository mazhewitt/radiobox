## Why

`.scratch/turn-audit-orchestrator-join-gap/01`: 240 "no orchestrator activity" rows were not dropped turns. 229 were turn_id propagation phantoms (orchestrator/resolver spans whose turn_id matches no wake event) that the audit turned into records and classified `non_command`. The other 11 were wake clips with no spans shipped at all (a Loki gap), which were also misreported as `non_command`.

## What Changes

- The turn_id join builds a record only for a turn_id with a wake clip or a `wake.capture*` span. Span-only turn_ids are dropped before the text-line proximity join and counted as `orphan_span_turn_ids` in the daily metrics.
- New top-level class `unobserved` (a clip with zero spans from any component), checked first. It is listed in the report and excluded from `commands` / `success_rate`.
- Daily metrics gain `unobserved` and `orphan_span_turn_ids`, and `commands` becomes `turns - non_commands - unobserved`.

## Impact

- `tools/turn_audit/src/{turns,classify,metrics,report,cli}.py` and their tests. The audit runs on the Mac Studio. No Pi deploy.
