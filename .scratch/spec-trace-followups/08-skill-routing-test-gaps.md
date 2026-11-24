# skill-routing: write the missing tests (37 gaps, 15 major, of which 2 have no test at all)

Status: done (2026-11-24: no gap of this work order is left in `.scratch/spec-traceability/TEST-GAPS.md`; what could not be proven is in `SET-ASIDE.tsv`) — was: ready-for-agent (work order over `.scratch/spec-traceability/TEST-GAPS.md`; a landed unit does not change this line, progress is in Comments. Maz, 2026-11-22: "test gaps can be ready for agent")
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1)

The list, with the code location and the target test file for each gap, is the
`skill-routing` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`skill-routing`:

1. major gaps where no test covers the scenario at all;
2. major gaps where a test covers part of it;
3. minor gaps.

"Major" means a regression would change what someone hears or whether a
spoken command works. Skip a gap whose scenario can only be proven against
real hardware or a live model; note it under Comments.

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

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U13 landed

Tests only; no production, visibility or test-seam changes. Both scenarios linked, none set aside.

- skill-routing/claimed-routes-are-unaffected-by-the-help-fragment: linked. `claimed_routes_are_unaffected_by_the_help_fragment` in crates/radiobox-orchestrator/src/skills/router_tests.rs. Two routers with the real skills in production order, one with `HelpSkill` appended as server.rs does. For "back to live" and "play the Beatles on Spotify" asserts the claiming skill, `RoutePath::Claimed`, no `picker_pick`, identical dispatch with and without help, and 0 aggregator fallthroughs.
- skill-routing/timer-phrasing-with-a-duration-never-routes-to-maths: linked. `timer_phrasing_with_a_duration_is_claimed_and_never_reaches_the_picker` in new crates/radiobox-orchestrator/tests/timer_claim_skips_picker.rs. Drives `/listen` end to end against a wiremock Ollama that would answer "maths"; asserts 0 `/api/chat` requests, `route_path` = claimed, `intent.skill` = timer.
- Mutation: spotify claim skipped, claim phase bypassed with help registered, `TimerSkill::claim` returning None, timer claim skipped (picker then routed to maths): each red, restored, green.
- Traceability: apply, promote --method mutation, scan --update-baseline, gen_test_gaps.py; scan --gate exit 0. `make test-local` exit 0. router_tests.rs formatting drift left alone.
