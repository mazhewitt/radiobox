# speech-understanding: write the missing tests (80 gaps, 43 major, of which 7 have no test at all)

Status: done (2026-11-24: no gap of this work order is left in `.scratch/spec-traceability/TEST-GAPS.md`; what could not be proven is in `SET-ASIDE.tsv`) — was: ready-for-agent (work order over `.scratch/spec-traceability/TEST-GAPS.md`; a landed unit does not change this line, progress is in Comments. Maz, 2026-11-22: "test gaps can be ready for agent")
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1)

The list, with the code location and the target test file for each gap, is the
`speech-understanding` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`speech-understanding`:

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

- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): unit U15 landed. Linked and promoted (mutation method): `speech-understanding/bare-stop-matches-playback-control` -> `skills::playback_control::bare_stop_tests::bare_stop_claims_playback_control_not_cancel_timer_or_stop_everything`. It asserts `PlaybackControlSkill::match_regex("stop")` is `Playback(Stop)` and that `TimerSkill::claim("stop")` and `StopEverythingSkill::claim("stop")` are None. The test lives in a new child module `playback_control/bare_stop_tests.rs` (not router_tests.rs: the claim there carries no resolved action; inline in mod.rs tripped the source-size tripwire). Three mutations (playback_control/mod.rs "stop"->Pause; stop_everything.rs regex loosened; timer.rs cancel regex loosened) each turned the test red; files restored. Production code unchanged. `make test-local` exit 0. Nothing set aside. TEST-GAPS.md regenerated.
- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): unit U16 landed. Linked: `speech-understanding/cli-stop-audio-resolves-to-playback-control` -> `listen_cli_stop_audio_resolves_to_playback_control_stop` (crates/radiobox-orchestrator/tests/http_listen.rs; source=cli, ASR stub "stop", LLM unreachable, resolver stub `state/playing-live`, asserts tool playback_control, action stop, heard_text "stop", `/stop` called once; red on Stop action string change and on dropping heard_text). Linked: `speech-understanding/minor-transcription-variants-tolerated` -> "Desert Island Disks" test in resolver/tests/unit/mergedSearch.test.ts, rewritten after an inert finding: asserts candidates[0] phonetic false, source tier1, uncapped token score, exactly one candidate; the token ride-along mutation now turns it red. Rebutted: the phonetic-off / distance-cap mutations are equivalent mutants here (token pass already contributes b006qnmr; the phonetic hit is dropped as a duplicate at mergedSearch.ts:233), so no honest test can observe them; phonetic path has its own linked tests. No production-code or test-seam change. Nothing set aside. `make test-local` exit 0; scan --gate exit 0. TEST-GAPS.md regenerated.
- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): unit U17 landed. Linked: `speech-understanding/listen-always-invokes-asr-on-a-wake-captured-wav` -> `listen_wakeword_wav_hits_asr_before_llm_and_llm_sees_only_stripped_text` (crates/radiobox-orchestrator/tests/http_listen.rs, tag at line 949). The Ollama stub records every whole /api/chat body; the test asserts no top-level or per-message `images` field, exactly one non-system message whose content is the JSON string "tell me about otters." (exact equality), and the event log starts with "asr" and contains "llm". Critic finding fixed (exact-equality on user content plus images checks). Mutations all red and restored byte-for-byte: images added in radiobox-voice/src/ollama.rs; stale context prepended in skills/llm_fallthrough.rs (old test stayed green); strip disabled at http/listen/mod.rs:281; earlier try_asr_fast_path bypass covers the ordering assertion (not re-run). No production, seam or visibility changes; rustfmt stray reformat reverted. Ledger row verified/mutation/opus; scan --gate exit 0; `make test-local` exit 0. Nothing set aside. TEST-GAPS.md regenerated.
- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): unit U18 landed. Linked and promoted (mutation): `next-utterance-produces-playback-control-action-next` -> `skills::playback_control::playback_utterance_tests::next_and_skip_utterances_emit_playback_next_and_hit_next_track_handler` (wiremock Spotify expects exactly 2 POST /v1/me/player/next); `previous-utterance-produces-playback-control-action-previous` -> `previous_and_go_back_utterances_emit_playback_previous`; `quieter-utterance-produces-playback-control-action-volume-down` -> `quieter_and_turn_it_down_utterances_emit_volume_down`. Critic finding fixed (option a): each test speaks the real phrase through the production router (`skill_router.route_claimed`, claimed by playback-control, tool playback_control, expected result.action), so the regex rows are under test. Mutations M1-M6 (drop next/skip regex, break previous regex, strip quieter variants, dispatch_skip direction, VolumeDown name, drop Next from skip branch) all red, restored byte-for-byte. No production code changed. `make test-local` exit 0; scan --gate exit 0. Nothing set aside. TEST-GAPS.md regenerated.
