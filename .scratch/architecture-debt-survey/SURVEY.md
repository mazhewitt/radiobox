# Architecture-debt survey — 2026-08-30

Method: improve-codebase-architecture skill (depth/seam/deletion-test lens),
three parallel explorations (crates/, resolver/, satellite/+deploy/+airplay/),
cross-checked against graphify god nodes. High-risk claims (committed browser
profile, dead voice_bridge, stale quadlets, workspace spike, parallel enums)
were verified directly before recording.

Standing constraint respected: per `.scratch/oversized-source-files` Decision 2,
none of these propose a line-count campaign. Everything is framed as seam work,
compatible with shrink-on-touch + the 800-line tripwire.

## Issues (roughly by priority)

- 01 — ~~Committed BBC browser profile w/ cookies + stale artifacts~~ DONE 2026-08-31 — promoted to `openspec/changes/remove-committed-bbc-profile`; tip fix + tripwire landed, password rotated + both hosts re-authed, history purged + force-pushed (issue file removed)
- 02 — Free deletions: dead voice_bridge.rs, archived router_race spike still in workspace, stale deploy/satellite/quadlets/ claiming source-of-truth, misc dead exports
- 03 — Scoped-LLM-call block copy-pasted across 8 orchestrator skills (+5x classify_voice_error)
- 04 — Command/ResolvedPlayable parallel 20-variant enums; adding a skill = ~8 edits in 3 crates
- 05 — post_listen (~610 lines) has no pure decision core — orchestrator lacks the turn_policy the satellite has
- 06 — ServerState 37-field god struct; env reads scattered past Config; 4 error vocabularies
- 07 — resolver playback.ts distributed god object (mutual-import knot, 22 __ForTests seams, zone.ts)
- 08 — resolver duplication clusters: span ceremony as control flow, twin refreshers, twin search legs, 4x error mapping, 4x live-shim URL, tier taxonomy drift, CSS-selector convention violations, wrong README
- 09 — satellite: turn_policy owns a thin slice of real policy; 4-layer config knobs (confidence already diverged 0.5 vs 0.72); import-time env reads; no conftest
- 10 — airplay_sidecar.py: four concerns, staleness predicate is a buried pure decision core
- 11 — deploy: per-service enumeration in 5 places, 4 verification surfaces, duplicated group_vars

## The one cross-cutting observation

The repo's own best pattern (satellite turn_policy: pure decision core + thin
driver) is the fix for its three worst testability findings — orchestrator
post_listen (05), airplay staleness (10), and the satellite drivers that
outgrew the policy (09). Meanwhile the resolver shows what happens when a
split is done by line count instead of by seam (07): four *Internal setters,
22 test back doors, and a no-reentrancy rule enforced by comments.
