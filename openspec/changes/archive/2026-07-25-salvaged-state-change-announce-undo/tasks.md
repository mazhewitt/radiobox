## 1. Surface the low-trust provenance flag on `ToolCall` (TDD)

- [x] 1.1 Write failing tests in `crates/radiobox-voice/src/ollama.rs`:
  `parse_native_response_with_string_arguments` asserts `!tc.salvaged` on
  a structured `tool_calls` response; new
  `salvaged_tool_call_is_marked_low_trust` asserts `tc.salvaged` on an F4-
  shaped prose body (`start_timer(duration_secs=1500, heard_text='forward
  wine, 25 minutes.')`).
- [x] 1.2 Add `salvaged: bool` to `radiobox_voice::tools::ToolCall`
  (`#[derive(Default)]`) plus `ToolCall::new`/`ToolCall::salvaged`
  constructors. Update `ollama.rs`'s structured-parse path to
  `ToolCall::new(...)` and `salvage_prose_tool_call` to
  `ToolCall::salvaged(...)`.
- [x] 1.3 Update pre-existing literal `ToolCall { name, arguments }`
  constructions in `radiobox-orchestrator` (`skills/spotify.rs` ×8,
  `tests/level4_e2e.rs` ×3) with `..Default::default()` so they keep
  compiling with `salvaged: false`. `radiobox-voice::tools`'s own test
  helper switches to `ToolCall::new`.
- [x] 1.4 `cargo test -p radiobox-voice` green.

## 2. Announce+undo confirmation for a salvaged `start_timer` (TDD)

- [x] 2.1 Write failing tests in `crates/radiobox-orchestrator/src/skills/timer.rs`:
  `structured_start_timer_confirmation_is_unchanged` (regression — happy
  path byte-identical confirmation + canned-id hint),
  `salvaged_start_timer_arms_and_announces_with_undo_hint` (timer is
  actually armed AND the confirmation carries the undo hint, no canned
  hint), `f4_replay_salvaged_start_timer_never_arms_silently` (F4-shaped
  replay: `duration_secs=1500`, `heard_text="forward wine, 25 minutes."`
  — confirmation text is non-empty and contains "cancel").
- [x] 2.2 Add `ack_for_set_salvaged(duration) -> Ack` to
  `crates/radiobox-orchestrator/src/timer/ack.rs` (`Ack::Speak`, no
  canned WAV) + export from `timer/mod.rs`; add
  `set_salvaged_is_always_piper_with_undo_hint` unit test in `ack.rs`.
- [x] 2.3 Thread `salvaged: bool` through `dispatch_timer` and
  `execute_start_timer` in `skills/timer.rs`. Regex-claimed dispatch
  always passes `false`. `TimerSkill::dispatch`'s scoped LLM path reads
  `tool_call.salvaged`, records `state_change.salvaged` on the
  `voice.intent` span before ending it, and passes it through.
  `execute_start_timer` picks `ack_for_set_salvaged` vs `ack_for_set` on
  the flag and adds `"salvaged": salvaged` to the result JSON.
  `cancel_timer` is deliberately left unchanged (see proposal.md) but a
  greppable `state_change.salvaged=true` audit line fires for both
  `start_timer` and `cancel_timer` when `salvaged` is true.
- [x] 2.4 Thread the same flag through the aggregator fallthrough path
  (`skills/llm_fallthrough.rs`'s `resolve_via_llm` / `dispatch_resolved`)
  so a salvaged `start_timer` reached via the aggregator (not just
  `TimerSkill`'s own scoped call) is covered too.
- [x] 2.5 Sanity-checked red→green manually: reverting the
  `ack_for_set_salvaged` branch in `execute_start_timer` locally makes
  `salvaged_start_timer_arms_and_announces_with_undo_hint` and
  `f4_replay_salvaged_start_timer_never_arms_silently` fail with the
  trusted-path ack text ("Timer set for 25 minutes"), confirming the
  tests actually exercise the fix.
- [x] 2.6 `cargo test -p radiobox-orchestrator` green (full suite, no
  regressions).

## 3. Critic-review follow-ups (real-seam HTTP coverage + observability parity)

- [x] 3.1 (Blocker) Added `spawn_ollama_picker_and_prose_stub` and
  `spawn_piper_capturing_text` to `tests/http_common/mod.rs`, plus
  `say_picker_routed_salvaged_start_timer_announces_undo_and_arms` in
  `tests/http_say_timer.rs` — an end-to-end `/say` test that enables the
  LLM skill-picker, forces it to pick `timer` for an utterance TimerSkill's
  own regex does NOT match ("forward wine, 25 minutes."), and returns
  prose (no `tool_calls`) from the scoped intent call. This exercises the
  REAL `ollama.rs` → `TimerSkill::dispatch`'s `let salvaged =
  chat_result.as_ref().map(|tc| tc.salvaged).unwrap_or(false)` →
  `dispatch_timer` plumbing, not a hand-passed `salvaged` literal. Verified
  red→green: temporarily hardcoding `salvaged = false` at that line makes
  the test fail on `result.salvaged` (`left: false, right: true`); restored
  and green.
- [x] 3.2 (Blocker) Added `spawn_ollama_returning_prose` to
  `tests/http_common/mod.rs` and
  `say_aggregator_salvaged_start_timer_announces_undo_and_arms` in
  `tests/http_say_timer.rs` — same F4 utterance, no picker configured, so
  the turn falls straight through to `LlmFallthroughSkill`'s single
  `/api/chat` call. Exercises `llm_fallthrough.rs`'s `let salvaged =
  tool_call.salvaged;` → `dispatch_resolved` → `dispatch_timer`. Verified
  red→green the same way: hardcoding `salvaged = false` there fails the
  test on the same assertion; restored and green.
- [x] 3.3 (Should-fix) `resolve_via_llm` in `llm_fallthrough.rs` now sets
  `state_change.salvaged` on its `voice.intent` span (`scope=aggregator`)
  before `span.end(...)`, mirroring `TimerSkill::dispatch`'s scoped-path
  span attr, so issue 06's nightly audit can join on the same attr name
  across both routes.
- [x] 3.4 (Should-fix) `proposal.md` — added a "Known accepted limitation"
  note: the undo hint can go stale if another `start_timer` arms before
  the user says "cancel" (bare cancel addresses the most-recently-set
  timer). No code change — documented as an accepted trade-off pending the
  multi-timer intent surface (issue 05) or the nightly audit surfacing it
  as a real collision.
- [x] 3.5 `cargo test -p radiobox-voice -p radiobox-orchestrator` green
  (full suite, no regressions) after all of the above.

## 4. OpenSpec change

- [x] 4.1 `proposal.md` — Why (F4/F5), the announce+undo decision vs the
  rejected echo-confirm shape, the enumerated scope (`start_timer` /
  `cancel_timer`, why only `start_timer`'s wording changes), the
  observability addition, and the known multi-timer undo-staleness
  limitation.
- [x] 4.2 `specs/voice-timers/spec.md` delta — MODIFIED "Voice command
  starts a timer" requirement: document the salvaged-path announce+undo
  confirmation alongside the unchanged canned/Piper prose, plus a new
  scenario.
- [x] 4.3 `openspec validate salvaged-state-change-announce-undo`.

## 5. Verify

- [x] 5.1 `make test-local` — full local gate, exit 0. — Done 2026-07-25, exit 0 (multiple confirmations during the loop).
- [x] 5.2 `make test-all` (local + Fusion VM) before calling this done,
  per repo convention. — Done 2026-07-25 (end-of-loop gate): make test-all green — local leg + VM e2e make-exit=0.
