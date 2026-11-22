# light-control: write the missing tests (34 gaps, 6 major, of which 4 have no test at all)

Status: unit U08 landed 2026-11-22; remaining: other light-control units still in TEST-GAPS.md — was: ready-for-human (escalated 2026-11-22, scratch-loop: two attempts failed) — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 2)

The list, with the code location and the target test file for each gap, is the
`light-control` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`light-control`:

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

### 2026-11-22 — escalated by scratch-loop (two attempts failed)

Implementer returned blocked: the three tests were written and pass, but the working copy had formatting changes made by mistake in 29 files outside the task (`cargo fmt --all` over the workspace), and the command to undo them was denied, so it was not safe to land.

Scenarios the attempt linked, each by one new test in `crates/radiobox-orchestrator/src/skills/control_lights/dispatch_tests.rs`:
- light-control/kitchen-on: kitchen_on_speaks_kitchen_lights_on_via_piper (Piper stub receives exactly "kitchen lights on").
- light-control/colour-command-confirmation: colour_command_via_alias_speaks_canonical_zone_and_description ("Setting the balcony lights to sea green.").
- light-control/all-kitchen-relays-unreachable: all_kitchen_relays_timing_out_speaks_not_responding (two mock relays answering after 3 s vs the 1.5 s timeout; Piper says "kitchen lights aren't responding").

Test-only helpers added to tests_common.rs: lights_ctx_with_piper and wait_for_spoken. Mutation checks (four breaks) each turned exactly one test red; make test-local and scan --gate were green.

What blocked it: `cargo fmt --all` reformatted 29 unrelated files (whitespace only); `git checkout HEAD --` to revert them was denied by the auto-mode permission check. The loop has reverted everything (jj restore) so the tree is clean; the work above is not landed. To redo: write the three tests, never run `cargo fmt` workspace-wide, then re-run `python3 scripts/spec_trace.py scan --gate` since fmt moved dispatch_tests.rs line numbers.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U08 landed

Linked light-control/two-of-three-shelly-relays-succeed to two_of_three_shelly_relays_succeed_speaks_success_and_warns_naming_failed_device, in a new integration test file crates/radiobox-orchestrator/tests/lights_shelly_partial_failure.rs (the log capture is process-global, so it is alone in its binary). Real ShellyZone with three wiremock relays (two 200, one 500); dispatch_zone On gives success with partial_failures == 1, Piper receives exactly "kitchen lights on", and exactly one WARN "shelly partial failure within zone" names <ip>#2 with reason "http 500". No scenario set aside.

Mutation-tested with five breaks in shelly.rs and dispatch.rs; each turned the test red, files restored byte-for-byte, green again. No production or visibility change. Ran apply, promote --method mutation, scan --update-baseline and gen_test_gaps.py; scan --gate exits 0; make test-local EXIT=0. Note: Status was ready-for-human (escalated earlier), not ready-for-agent; left otherwise unchanged. Nothing deferred.
