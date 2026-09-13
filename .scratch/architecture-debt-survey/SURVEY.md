# Architecture-debt survey — 2026-08-30

Method: improve-codebase-architecture skill (depth/seam/deletion-test lens),
three parallel explorations (crates/, resolver/, satellite/+deploy/+airplay/),
cross-checked against graphify god nodes. High-risk claims (committed browser
profile, dead voice_bridge, stale quadlets, workspace spike, parallel enums)
were verified directly before recording.

Standing constraint respected: per `.scratch/archive/oversized-source-files` Decision 2,
none of these propose a line-count campaign. Everything is framed as seam work,
compatible with shrink-on-touch + the 800-line tripwire.

## Issues (roughly by priority)

- 01 — ~~Committed BBC browser profile w/ cookies + stale artifacts~~ DONE 2026-08-31 — promoted to `openspec/changes/archive/2026-09-13-remove-committed-bbc-profile`; tip fix + tripwire landed, password rotated + both hosts re-authed, history purged + force-pushed (issue file removed)
- 02 — Free deletions: dead voice_bridge.rs, archived router_race spike still in workspace, stale deploy/satellite/quadlets/ claiming source-of-truth, misc dead exports — TRIAGED 2026-08-31 `ready-for-agent`. Unit B (quadlets) PROMOTED → `openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/`, **DONE 2026-09-13** (deleted + tripwire, change archived); Unit A (pure code deletions) DONE 2026-08-31. 2 claims falsified, 1 re-scoped (`legacy.rs` is half-live — `play` is on the live playback path); `claims_via_regex` moved to 04. Issue file kept at promotion (siblings 03–11 live in this directory)
- 03 — Scoped-LLM-call block copy-pasted across 8 orchestrator skills (+5x classify_voice_error)
- 04 — Command/ResolvedPlayable parallel 20-variant enums; adding a skill = ~8 edits in 3 crates
- 05 — post_listen (~610 lines) has no pure decision core — orchestrator lacks the turn_policy the satellite has
- 06 — ServerState 37-field god struct; env reads scattered past Config; 4 error vocabularies
- 07 — resolver playback.ts distributed god object (mutual-import knot, 22 __ForTests seams, zone.ts)
- 08 — resolver duplication clusters: span ceremony as control flow, twin refreshers, twin search legs, 4x error mapping, 4x live-shim URL, tier taxonomy drift, CSS-selector convention violations, wrong README
- 09 — satellite: turn_policy owns a thin slice of real policy; 4-layer config knobs (confidence already diverged 0.5 vs 0.72); import-time env reads; no conftest
- 10 — airplay_sidecar.py: four concerns, staleness predicate is a buried pure decision core
- 11 — deploy: per-service enumeration in 5 places, 4 verification surfaces, duplicated group_vars
- 12 — ~~`content-resolution-service` spec contradicts itself on whether the orchestrator may call `/resolve` (`:8`/`:143` vs `:171`)~~ DONE 2026-09-11 — spec-only change `fix-content-resolution-service-spec-contradiction` archived: `:8` retired, delegation requirement rewritten in both `content-resolution-service` and `content-resolution` to name the real surface (`/resolve/candidates`, `/resolve/chosen`, `/play`, `/play/chosen`); issue file removed. Residual, not fixed: the playback-API requirement still lists `kind: live_radio|podcast|on_demand` while the resolver accepts `live_radio|audio` — carry it on the next `/play` delta (bbc-episode-navigation 01)

Filed elsewhere from this survey's review work: `.scratch/bbc-search-endpoint-missing/` — `search_bbc_sounds` calls a `GET /resolve` route the resolver never registers and never checks the status, so a 404 body reaches the user as search results; the contract test passes because its mock serves an endpoint the real resolver doesn't.

## The one cross-cutting observation

The repo's own best pattern (satellite turn_policy: pure decision core + thin
driver) is the fix for its three worst testability findings — orchestrator
post_listen (05), airplay staleness (10), and the satellite drivers that
outgrew the policy (09). Meanwhile the resolver shows what happens when a
split is done by line count instead of by seam (07): four *Internal setters,
22 test back doors, and a no-reentrancy rule enforced by comments.
