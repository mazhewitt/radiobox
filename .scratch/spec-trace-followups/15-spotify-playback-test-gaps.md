# spotify-playback: write the missing tests (44 gaps, 6 major, of which 1 have no test at all)

Status: done (2026-11-24: no gap of this work order is left in `.scratch/spec-traceability/TEST-GAPS.md`; what could not be proven is in `SET-ASIDE.tsv`) — was: ready-for-agent (work order over `.scratch/spec-traceability/TEST-GAPS.md`; a landed unit does not change this line, progress is in Comments. Maz, 2026-11-22: "test gaps can be ready for agent")
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 2)

The list, with the code location and the target test file for each gap, is the
`spotify-playback` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`spotify-playback`:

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

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): U22 episode-selection-is-identical-on-the-aggregator-path

Scenario spotify-playback/episode-selection-is-identical-on-the-aggregator-path is LINKED with 5 tests in crates/radiobox-orchestrator/src/skills/spotify_bare_play_tests.rs; nothing set aside. Test-only, no production edits.
- Tests: aggregator_show_with_previous_selector_plays_the_resolved_episode_uri, aggregator_unrecognised_selector_defaults_to_latest_episode, aggregator_selector_that_resolves_nothing_speaks_not_found_and_does_not_play, aggregator_date_selector_on_coarse_precision_show_speaks_by_day_error_and_does_not_play, aggregator_episode_lookup_failure_falls_back_to_show_context.
- Critic finding fixed: the "spoken misses" clause is now asserted on the text actually sent to a Piper wiremock `/speak` (SpeechDoubles harness; bare_play_ctx_with_config split out), plus no PUT /play.
- Mutations (speak_error removal, SPOTIFY_EPISODE_NOT_FOUND / COARSE_PRECISION constants, CoarsePrecision->NotFound mapping) all turn tests red; files restored. Linked via apply + promote --method mutation --by opus; baseline updated; TEST-GAPS.md regenerated; scan --gate exit 0; make test-local exit 0.
- Limit: spoken text observed at the Piper HTTP boundary (TTS request body), not as audio. Nothing deferred.
