# weather-forecast: write the missing tests (31 gaps, 3 major, of which 2 have no test at all)

Status: ready-for-agent — units U28 (gemma-timeout-falls-back-to-the-template), U29 (skill-speaks-via-dispatch-confirmation-and-returns-confirmation-none) landed 2026-11-22; remaining: other weather-forecast units in TEST-GAPS.md — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 2)

The list, with the code location and the target test file for each gap, is the
`weather-forecast` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`weather-forecast`:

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

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U28
Linked weather-forecast/gemma-timeout-falls-back-to-the-template to gemma_timeout_speaks_template_within_bound_and_warns_timeout (new crates/radiobox-orchestrator/src/skills/weather/gemma_timeout_tests.rs, registered in weather/mod.rs). Passed on unchanged code: a test gap, not an out-trade; no production change, no test seam (swaps public ServerState.voice_config via Arc::get_mut). Stubs: Ollama /api/chat never answers (client timeout 60 s so only the 4 s prose bound ends it), Piper stub records /speak text; dispatch_weather on Voice channel; logs via thread-local subscriber. Asserts: dispatch takes 4-4.8 s; state ok, spoken == template, Piper got it once; WARN "Gemma prose call timed out, using template" present and "failed" absent. Real clock, adds ~4 s to lib tests. Mutations (all red, dispatch.rs restored, cmp-verified): timeout 5 s (after tightening bound 5.5 -> 4.8), empty string on timeout, "failed" log message. Ledger row added, baseline line dropped, TEST-GAPS.md regenerated, scan --gate 0. make test-local exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U29
Linked weather-forecast/skill-speaks-via-dispatch-confirmation-and-returns-confirmation-none to channel_dispatch_tests.rs::voice_prose_is_spoken_once_via_dispatch_confirmation_and_confirmation_is_none. Runs a Voice-channel dispatch_weather for each prose source (Gemma-composed via Ollama stub; template via Ollama 500). Asserts state ok, spoken == prose, recording Piper /speak stub got exactly vec![prose] (spoken once via dispatch_confirmation), and outcome.confirmation is None. No router-level assertion: the router speaks only outcome.confirmation (None) and Piper saw one /speak, so no second TTS render. Mutations (all red, files cmp-restored, green again): M1 remove dispatch_confirmation at dispatch.rs:229 (Piper recorded nothing); M2 duplicate it (2 calls); M3 outcome.rs:59 confirmation Some(...) (is_none failed). Test-only: spawn_piper moved from gemma_timeout_tests.rs to channel_mocks.rs as pub(super); unused Value import dropped. spec_trace apply + promote --method mutation done, baseline line dropped, TEST-GAPS.md regenerated, scan --gate 0, make test-local exit 0. Nothing deferred.
