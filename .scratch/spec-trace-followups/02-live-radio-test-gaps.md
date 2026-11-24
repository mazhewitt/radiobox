# live-radio: write the 18 missing tests (3 major)

Status: done (2026-11-24: no gap of this work order is left in `.scratch/spec-traceability/TEST-GAPS.md`; what could not be proven is in `SET-ASIDE.tsv`) — was: ready-for-agent (work order over `.scratch/spec-traceability/TEST-GAPS.md`; a landed unit does not change this line, progress is in Comments. Maz, 2026-11-22: "test gaps can be ready for agent")
Priority: medium (the 3 major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace pilot)

The list, with the code location and the test file for each gap, is the
`live-radio` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves.
Most of these are one unasserted clause of a scenario whose other clauses are
already tested, so the usual change is an extra assertion or one more case in
an existing test file.

## Units

This is a multi-unit issue, major gaps first.

Major (a regression here would change what someone hears):

1. `live-radio/a-uk-session-never-picks-up-the-ww-feed-on-rewind` — assert the
   rewind variant is fetched from the UK base when the shim URL has no feed
   query. `resolver/tests/unit/liveShim.test.ts`.
2. `live-radio/auto-swap-failure-falls-back-to-existing-watchdog-error-path` —
   assert that when the auto-swap retry also fails, playback ends in
   `playback_stalled_repeatedly`.
   `resolver/tests/unit/playback-behaviour/liveShim.test.ts`.
3. `live-radio/play-a-station-for-live-listening-happy-path` — assert `/play`
   reaches `state: "playing"` with no `duration`.
   `resolver/tests/unit/playRoute.test.ts`.

Then the 15 minor gaps in the order `TEST-GAPS.md` lists them.

## Rules for every unit

- **Mutation-test the new test.** Break the code path it claims to cover,
  confirm it goes red, restore the code byte-for-byte, confirm green. A test
  that has not been seen to fail does not count.
- **A new test that fails on unchanged code is not a test gap.** "The code
  implements it" was a judgement from reading the code. If the honest test is
  red, stop, do not adjust the test to pass, set this unit aside with a note
  under Comments, and report it: the scenario goes back to adjudication as an
  out-trade.
- **Link it.** Put `// spec: <scenario id>` above the test and add the ledger
  row as verified by mutation:
  `python3 scripts/spec_trace.py apply --by <who> <links file>` then
  `python3 scripts/spec_trace.py promote --method mutation --by <who> <scenario id>`.
  A links file is `{"capability": ..., "chunk": ..., "rows": [{"scenario_id",
  "verdict": "linked", "tests": [{"file", "test_name", "line"}], "reason"}]}`
  (`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).
- Regenerate the list afterwards:
  `python3 .scratch/spec-traceability/tools/gen_test_gaps.py`.
- Do not edit `openspec/specs/` from this ticket. If a scenario turns out to be
  wrong, that is an out-trade for the main session.

## Unit size and landing (changed 2026-11-22)

A unit is a group of gaps for one capability that go in the same test file,
not a single gap; the run that works this ticket lists its units. One gap per
iteration would take the loop hundreds of hours.

When a unit lands, do not change the Status line and do not mark this ticket
done: it stays `ready-for-agent` until its part of `TEST-GAPS.md` is empty. Add
one Comments entry per unit naming the scenarios linked and the scenarios set
aside (red on unchanged code, or provable only on hardware), with the reason.
Regenerate `TEST-GAPS.md` and commit it with the unit.

## Comments
