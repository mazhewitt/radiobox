# live-radio: minor defects found by the spec-trace pilot

Status: needs-triage (2026-11-22 — one item; needs a decision on where the fix goes before it is agent-ready)
Priority: low
Reported: 2026-11-22
Reporter: claude (spec-trace pilot, `.scratch/spec-traceability/runs/pilot-live-radio/`)

Minor defects are spec-vs-code differences where the spec is right, the code
is wrong, and the effect is not something a listener would notice. Method and
evidence rules: `.scratch/spec-traceability/01-out-trade-adjudication.md`.

## 1. An unknown station name no longer lists the available stations

Scenario: `live-radio/unknown-station-name` ("the orchestrator returns an
error listing available station names").

- **What happens now:** `radiobox play radio99` prints only
  `Unknown station 'radio99'`. The resolver raises it
  (`resolver/src/resolver/cascade.ts:34`) and the orchestrator passes it
  through unchanged (`crates/radiobox-orchestrator/src/skills/bbc.rs:912`).
  `stations::all_stations()` has no caller outside `radiobox-common`.
- **When it broke:** commit `4f77d57e` ("Slice 5 complete") deleted the
  orchestrator's `resolve_live_radio`, which built
  `Unknown station '{name}'. Available stations: ...`. The listing was not
  carried over when resolution moved to the resolver, and nothing records a
  decision to drop it.
- **Why it went unnoticed:** the test that asserts it,
  `crates/radiobox-orchestrator/tests/level3_cli.rs::cli_play_unknown_station_shows_available`,
  is behind `skip_if_no_infra!()`, and no make target sets the environment it
  needs, so it never runs.
- **Who is affected:** someone using the CLI. A spoken request for an unknown
  station goes through skill routing, not this path.

Decision needed before fixing:

1. Where the list is added: the resolver's `unknown_entity` message, or the
   orchestrator on receiving that error for a live-radio play. The orchestrator
   owns the station table (`radiobox-common/src/stations.rs`), so it is the
   more natural place, but check that a spoken turn cannot end up reading the
   whole station list aloud.
2. Whether the infra-gated test should become an ordinary test against a
   stubbed resolver, so the behaviour is proven in `make test-local`.

The other option is to decide nobody needs the listing and correct the spec.
The surviving test is the only sign that it is still wanted.

Fix by TDD (`CLAUDE.md`): a failing test first, then the change, then tag the
test `// spec: live-radio/unknown-station-name` and add the ledger row with
`python3 scripts/spec_trace.py apply`.

## Comments
