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
- 03 — ~~Scoped-LLM-call block copy-pasted across 8 orchestrator skills (+5x classify_voice_error)~~ DONE 2026-09-21 (`skills/scoped_extract.rs`; archived to `.scratch/archive/architecture-debt-survey/`)
- 04 — Command/ResolvedPlayable parallel 20-variant enums; adding a skill = ~8 edits in 3 crates
- 05 — ~~post_listen (~610 lines) has no pure decision core — orchestrator lacks the turn_policy the satellite has~~ DONE 2026-09-27 (`http/listen/turn_decision.rs`, 4 seams 09-23/24, `make test-all` green 09-27; archived to `.scratch/archive/architecture-debt-survey/`; residual `on_demand.rs::execute` noted in the file)
- 06 — ServerState 37-field god struct; env reads scattered past Config; 4 error vocabularies
- 07 — **unit 0 ratchet LANDED 2026-09-27** (22dbab42; design decided 2026-09-27: lifecycle-first scopes Player ⊃ Episode ⊃ Spawn, inner-out units, ADR + programme not an OpenSpec change; next: placements scout + ADR draft; gate make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder) resolver playback.ts distributed god object (mutual-import knot, 23 __ForTests seams, zone.ts)
- 08 — **R1–R7 + DBG LANDED 2026-09-27** (R1–R6 ce5b2ba6..e2fdb6ed; follow-on R7 tierSpans d8151993 + §7 debug-route gate 554cc758, critic-passed; gate make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder; remaining: §6 tiers deferred-not-wontfix, rides the next /play delta with item 12's residual; now ready-for-human) resolver duplication clusters: span ceremony as control flow, twin refreshers, twin search legs, 4x error mapping, 4x live-shim URL, tier taxonomy drift, CSS-selector convention violations, wrong README
- 09 — **S1–S8 LANDED 2026-09-27** (S1–S7 6da0d03a..48c08c91; follow-on S8 template defaults 9eba328f: 24 `| default(...)` dropped from wakeword.env.j2, keys in group_vars/all.yml, render diff empty; gate make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder; remaining: confidence/VAD layer divergence is Maz's call — ready-for-human) satellite: turn_policy owns a thin slice of real policy; 4-layer config knobs (confidence already diverged 0.5 vs 0.72); import-time env reads; no conftest
- 10 — airplay_sidecar.py: four concerns, staleness predicate is a buried pure decision core
- 11 — **free parts LANDED 2026-09-27** (D1 §3 group_vars → all.yml 67360fd6, D2 §4 dead `_lib/remote.py` + `vm/smoke_test.py` deleted a68a4b59, D3 shared e2e preamble `_e2e_lib.sh` 811ce447; gate make deploy-vm + make test-all EXIT=0 (2nd attempt; the 1st failed at Gathering Facts on a stale /tmp/ansible-facts interpreter cache left by the implementers' `ansible -c local` renders — cache cleared, not a code fault); wakeword.env on the VM matches the S8 after-render byte-for-byte except the PROBE placeholder; §1 quadlet loop deferred to the next new service; §2 still a design call — ready-for-human) deploy: per-service enumeration in 5 places, 4 verification surfaces, duplicated group_vars
- 12 — ~~`content-resolution-service` spec contradicts itself on whether the orchestrator may call `/resolve` (`:8`/`:143` vs `:171`)~~ DONE 2026-09-11 — spec-only change `fix-content-resolution-service-spec-contradiction` archived: `:8` retired, delegation requirement rewritten in both `content-resolution-service` and `content-resolution` to name the real surface (`/resolve/candidates`, `/resolve/chosen`, `/play`, `/play/chosen`); issue file removed. Residual, not fixed: the playback-API requirement still lists `kind: live_radio|podcast|on_demand` while the resolver accepts `live_radio|audio` — carry it on the next `/play` delta (bbc-episode-navigation 01)

Filed elsewhere from this survey's review work: `.scratch/bbc-search-endpoint-missing/` — `search_bbc_sounds` calls a `GET /resolve` route the resolver never registers and never checks the status, so a 404 body reaches the user as search results; the contract test passes because its mock serves an endpoint the real resolver doesn't.

## The one cross-cutting observation

The repo's own best pattern (satellite turn_policy: pure decision core + thin
driver) is the fix for its three worst testability findings — orchestrator
post_listen (05), airplay staleness (10), and the satellite drivers that
outgrew the policy (09). Meanwhile the resolver shows what happens when a
split is done by line count instead of by seam (07): four *Internal setters,
22 test back doors, and a no-reentrancy rule enforced by comments.

## Re-verification 2026-09-27 (HEAD 5ccc7d8f)

Every open item (04, 06–11) was re-checked claim by claim against the current
tree; the per-claim tables are in each file's Comments. Net: **all seven are
still valid**, none has been partly fixed enough to close, and four got worse:

- 04 — enums now 21+21 (`ListEpisodes`); the real edit-site count is 11–13, not 8; the demux fans out to 15 entry points across 12 skills; prompt+tools are now assembled in two places with no parity test.
- 06 — ServerState 37 → 40 fields; direct access ~32 → 46 files; `waste_schedule` is now a dead field; 21 env-read sites outside Config.
- 07 — the knot got denser with every feature: 9/10 siblings import playback.js, 3 new cycle edges + a mutable-tracker accessor from the 09-24 watchdog work, 23 test seams.
- 08 — empty spans 12 → 17 (three features each had to add dummies); a third phonetic matcher now lives in Rust. Fixed: dead `liveShimUrl`, the `LIVE_HLS_BASE_URL` mirror, `/chosen` shared step. Wrong when written: browser/cascade/schedules *were* tested; only `auth.ts` is not.
- 09 — satellite unchanged since Aug 30; a second knob (detector VAD 0.0 / 0 / 0.5) has diverged across the layers; the dual warm-up flag is live on the Pi.
- 10 — sidecar untouched since June; "on next edit" never fired; today's cold-boop issue is about the very predicate it wants extracted.
- 11 — verify surfaces all grew (verify.sh 1261, health-check.sh 736, role 667 + a 4th unit list); `_lib/remote.py` and `vm/smoke_test.py` are dead; four group_vars keys are triplicated (already in all.yml).

Free deletions surfaced by the re-check (verified dead, no decision needed):
`ServerState.waste_schedule` (06), `deploy/_lib/remote.py` + its test (11),
`deploy/vm/smoke_test.py` + its test (11), the four triplicated group_vars keys
(11). Stale-doc fixes: `turn_policy.py:14-15` + `test_turn_policy.py:14`
driver name (09), `scoped_extract.rs:9-12` header (04), `watchdog.ts:1-4`
rate-limit header + the two no-longer-verbatim "Extracted verbatim" headers
(07), `resolver/README.md:10,14-38` (08), `detect_loop.py:239` (09).
