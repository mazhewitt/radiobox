## 1. Implement the fuzzy wake-prefix table (TDD)

- [x] 1.1 Write failing tests in `crates/radiobox-orchestrator/src/wake_phrase.rs` from the real transcripts in the issue and the medium.en bench: `my job is resume.` → `resume.`; `my job is resume playing.` → `resume playing.`; `great jarvis, increased volume.` → `increased volume.`; `great jarvis, play radio 4.` → `play radio 4.`; `great jarvis pause.` → `pause.`; `good job, it was a play radio 4.` → `it was a play radio 4.`; `your job is increase volume.` → `increase volume.`; `the day job is resume playing.` → `resume playing.`; `my job is.` → `StrippedEmpty`. Plus negatives: fuzzy component misses on `play the my job is done podcast` (mid-utterance); `strip_wakeword` misses on `play radio 4` (no wake residue); `source=follow_up` never fuzzy-strips even for table-matching transcripts without a hey/hi/ok/okay/ay/may/my prefix.
- [x] 1.2 Add `FUZZY_WAKE_PREFIXES` data table, `tokenize`, `strip_fuzzy_wake_prefix`, and the composed `strip_wakeword(transcript, pattern) -> (StripOutcome, Option<String>)` entry point to `wake_phrase.rs`. `maybe_strip`'s signature and behaviour are untouched.
- [x] 1.3 `cargo test -p radiobox-orchestrator wake_phrase` green; confirm all pre-existing `wake_phrase` tests still pass unmodified.
- [x] 1.4 (Critic review blocker) Drop the `&["play", "jarvis"]` entry — `strip_fuzzy_wake_prefix("play jarvis cocker")` regressed a legitimate command ("play Jarvis Cocker", Pulp) by stripping it to "cocker". Removed the entry from `FUZZY_WAKE_PREFIXES`; removed/replaced the `fuzzy_strips_play_jarvis_prefix_medium_en` test with negatives (`fuzzy_does_not_strip_play_jarvis_artist_name`, `fuzzy_does_not_strip_play_jarvis_artist_name_with_provider_suffix`) asserting via both `strip_fuzzy_wake_prefix` and the composed `strip_wakeword`. Rationale documented in `proposal.md`'s "Rejected entry" section.
- [x] 1.5 (Critic review should-fix) Added `fuzzy_wake_prefix_entries_have_unique_first_words`, a unit test enforcing the "first word is distinct" invariant the table's doc comment claims, so a future table edit that breaks it fails CI instead of silently changing behaviour by match order.

## 2. Wire into the `/listen` call site

- [x] 2.1 `crates/radiobox-orchestrator/src/http/listen/mod.rs`: for `source=wakeword`, call `strip_wakeword` instead of `maybe_strip`; other sources keep calling `maybe_strip`.
- [x] 2.2 Add `stripped_fuzzy` (bool) and `fuzzy_removed` (text or `-`) fields to the "post-ASR transcript ready" log line and the `wake.stripped_empty` short-circuit log line.
- [x] 2.3 `cargo build -p radiobox-orchestrator` clean; `cargo test -p radiobox-orchestrator` green (full suite, no regressions).
- [x] 2.4 (Critic review blocker) Add an integration test exercising the actual `/listen` handler wiring, not just the pure `wake_phrase` unit tests: `crates/radiobox-orchestrator/tests/http_listen.rs::listen_wakeword_fuzzy_strip_reaches_playback_regex_not_raw_transcript`. Uses a real gRPC ASR stub (mirroring the pattern already in `tests/http_listen_follow_up.rs`) returning `"my job is resume."`, posts `source=wakeword`, and asserts the response's error kind is `playback_failed` (the closed-vocab `playback_control` regex claimed the fuzzy-stripped "resume." directly, no LLM call) rather than `ollama_unreachable` (which is what the raw, unstripped transcript would produce by falling through to the LLM aggregator against a deliberately-unreachable Ollama stub). Verified the test actually catches the regression: reverting the `http/listen/mod.rs` wiring change locally makes it fail with the raw-transcript `ollama_unreachable` outcome, as expected.

## 3. OpenSpec change

- [x] 3.1 `proposal.md` — Why (F2/F3/F7 + medium.en's residual wake-prefix garble), the table entries shipped, the guards, the sibling coupling with `bump-asr-to-medium-en`, the rejected `play jarvis` entry, and the risk/operational notes on `good job`/`job is` safety and the no-kill-switch redeploy cost (critic review should-fix).
- [x] 3.2 `specs/speech-understanding/spec.md` delta — MODIFIED "Wake-phrase strip before LLM invocation" requirement: add the fuzzy table pass (ordering, guards, observability fields) alongside the unchanged regex-pass prose. Updated after the `play jarvis` entry was dropped.
- [x] 3.3 `openspec validate fuzzy-wake-prefix-strip`.

## 4. Verify

- [x] 4.1 `make test-local` — full local gate, exit 0.
- [x] 4.2 `make test-all` (local + Fusion VM) before calling this done, per repo convention. — Done 2026-07-25 (end-of-loop gate): local leg green, VM e2e green (make-exit=0), incl. the wakeword fixture round-trips exercising the deployed strip path.
