# playback: write the missing tests (54 gaps, 11 major, of which 2 have no test at all)

Status: ready-for-agent — unit U11 landed 2026-11-22; remaining: the other playback gaps in TEST-GAPS.md (9 major left, then minor) — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1)

The list, with the code location and the target test file for each gap, is the
`playback` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`playback`:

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

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U10: stop-does-not-switch-the-provider

Linked playback/stop-does-not-switch-the-provider to the test `spotify_stop_pauses_and_leaves_provider_spotify` in crates/radiobox-orchestrator/src/skills/playback_control/pause_resume_stop.rs (`// spec:` tag at line 338). Nothing set aside. Test-only seam: `spotify_ctx_with(dir, accounts, api, tweak)` in tests_common.rs; production code unchanged.

The idle second stop is modelled with wiremock Spotify: first PUT /v1/me/player/pause answers 204, second answers 403 "Restriction violated" (spotify/playback.rs:9-16), which takes the Err path. The test runs with TTS enabled against mock TTS and satellite servers, asserting the failed stop is silent (`existing_error_tts` None, zero TTS requests) and the provider stays Spotify. Critic finding accepted and fixed: without TTS wired in, mutant M3 survived.

Mutants (all red, file restored byte-for-byte): M1 switch_provider(Bbc) on failure path; M2 Pause→Resume; M3 silent-stop exception removed; M4 switch_provider(Bbc) on success path. make test-local EXIT=0; scan --gate exit 0; TEST-GAPS.md regenerated. make test-all not run.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U11: successful-bbc-dispatch-sets-current-provider

Linked playback/successful-bbc-dispatch-sets-current-provider with two tests in crates/radiobox-orchestrator/src/skills/bbc_tests.rs, both starting from provider Spotify. (1) dispatch_live_station_success_switches_provider_from_spotify_to_bbc: dispatches "play radio 4" through BbcSkill::dispatch, resolver /play answered by contract("play/live-radio"), asserts provider becomes Bbc. (2) dispatch_scoped_audio_success_switches_provider_from_spotify_to_bbc: dispatches a stored Audio(NEWS_PROGRAMME_PID), /play answered by contract("play/tier1"), asserts provider becomes Bbc. Both green on unchanged code.

Mutation check: switch_provider(Bbc) -> Spotify at bbc.rs:703 turned only the live test red; same change at bbc.rs:822 turned only the scoped test red. bbc.rs restored byte-for-byte. Ran apply, promote --method mutation, scan --update-baseline and gen_test_gaps; scan --gate exits 0. make test-local exit 0. Production code unchanged, no test seam needed. No scenario set aside. Nothing deferred.
