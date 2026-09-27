# Orchestrator: post_listen is a ~610-line turn with no pure decision core (satellite already solved this)

Status: done (2026-09-27 — final gate `make deploy-vm` + `make test-all` EXIT=0 on the Fusion VM covering seams 2–4; archived) — was: ready-for-agent (all four seams landed 2026-09-24; only `make deploy-vm` + `make test-all` for seams 2–4 remain, owed at the scratch-loop's final gate, then archive) — was: ready-for-agent (seam 3 code landed 2026-09-24; seam 4 next; make test-all owed for seams 2+3 at the final gate) — was: ready-for-agent (seam 2 code landed 2026-09-23, make test-all outstanding for the final gate; seams 3–4 next) — was: ready-for-agent (seam 1 done 2026-09-23 incl. make test-all; seams 2–4 next, one per loop iteration) — was: ready-for-human (escalated 2026-09-22 on environment-flake gate reds, since cleared) — was: ready-for-agent (greenlit 2026-09-22, Maz — the only survey item greenlit; 04/06–11 stay parked) — was: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (testability of the most behaviour-critical path)

## Problem

`crates/radiobox-orchestrator/src/http/listen/mod.rs:185-793` — the turn
lifecycle (span setup, empty-transcript short-circuit, follow-up resolution,
routing, Ok/Err shaping, TTS diagnostics, activation recording,
conversation-epoch bookkeeping) is one uninterrupted async body. The submodules
(`ingest.rs`, `asr.rs`, `follow_up.rs`, `activation.rs`) carved out the easy
seams, but the decision tree itself has no pure core: inline coverage for the
module is 157 lines, everything else is exercised only through full-server
integration tests (`tests/http_listen*.rs`, ~1900 lines).

CONTEXT.md holds up the satellite's `turn_policy.py` as the model: "two pure
functions over plain facts… testable as an input→action table with no audio
device, no orchestrator, no fixtures". The orchestrator's equivalent turn has
no such policy object — and the bug-storm assessment already concluded the
failures that hurt were ones the integration suite doesn't catch.

Related, same shape at smaller scale: `on_demand.rs::execute` (248-457) — the
pure parts (`classify_llm_outcome`, `verdict_for_outcome`, `offered_shortlist`)
ARE extracted and well-tested, but the remaining orchestration (resolver race,
spawned TTS interstitial with hand-carried epoch/warmup, load-bearing
`tracing::info!` contract, four trailing side effects) is unreachable from a
unit test.

## Deepening opportunity

Extract a pure `TurnDecision` (facts in → action out) mirroring
`turn_policy.py`, with `post_listen` as the driver that gathers facts and
enacts results. The decision table becomes unit-testable; the integration suite
stops being the only witness to routing/suppression rules. This is the highest-
leverage testability item in the survey and directly addresses the corpus-replay
/ health-probe blind spots called out in the bug-storm assessment.

## Comments

- 2026-09-22 (Maz, via Claude, batch triage): **decision — GO, one seam per commit.** Extract a pure `TurnDecision` (facts in → action out) from `post_listen` in `crates/radiobox-orchestrator/src/http/listen/mod.rs`, mirroring the satellite's `turn_policy.py` and the in-repo `decide_episode_play` / `episode_step` precedent. Sequencing for the loop: (1) the empty-transcript / non-speech / courtesy short-circuit decision; (2) follow-up resolution; (3) routing choice and Ok/Err shaping; (4) the trailing side effects (activation recording, epoch bookkeeping) as an enacted action list. Each iteration: table-test the extracted decision, keep the existing `tests/http_listen*.rs` suite green unchanged (it is the regression oracle — do not edit assertions), `make test-local` per commit, `make test-all` before calling a seam done. No behaviour change is allowed; a critic pass per seam checks for inert tests. Promote to an OpenSpec change only if a spec-visible behaviour turns out to need clarifying. `on_demand.rs::execute` is out of scope until the four seams above land.

- 2026-09-22 (scratch-loop, escalation): **two loop attempts failed; working copy reverted.**
  - Attempt 1: `make test-local` RED (EXIT=2, `make: *** [test-local] Error 101`). Not the known size-gate self-test false red (that is the last leg) — it failed earlier in the contracts leg (`make test-contracts`, Rust side): the test binary `target/debug/deps/radiobox_orchestrator-75f31d2d16d5ed71` run with filter `contracts` was killed by signal 9 (SIGKILL) on start. Earlier orchestrator lib tests all passed; no assertion failures in the log. Looks environmental (macOS fresh-exec kill of a newly built binary, or memory pressure) but unconfirmed. Suggested next step: run `cargo test -p radiobox-orchestrator --lib contracts` alone to see if the SIGKILL recurs.
  - Attempt 2: `make test-local` RED (exit 2). Only failures: 3 errors in the deploy-lib leg (`Ran 268 tests, FAILED (errors=3)`), all `subprocess.TimeoutExpired` after 20s in `deploy/_lib/tests/test_whatsapp_pair.py` (`test_journal_polls_anchor_at_restart_timestamp`, `test_poll_budget_is_configurable_via_env_and_fast`, `test_polls_until_qr_appears_and_renders_it`) — the known load/fresh-exec timeout flake, not a regression. All other legs passed: Rust cargo tests no failures, resolver vitest 722/722 (49 files), contracts 18/18.
  - Both reds look like environment flakes rather than defects in the seam-1 `TurnDecision` extraction (`http/listen/turn_decision.rs` + tests), but the loop cannot land on a red gate. A human should re-run the gate on a quiet machine and, if green, re-dispatch seam 1.

- 2026-09-23 (Claude, resuming the interrupted scratch-loop run): **seam 1 landed; the escalation above was a false red.** Restored the loop's final seam-1 diff from the jj working-copy history and re-ran the gate on a quiet machine: `cargo test -p radiobox-orchestrator --lib turn_decision` 3/3, and `make test-local` EXIT=0 with every leg green, including the contracts leg that had been SIGKILLed (8/8) and the deploy-lib leg. The earlier reds were the macOS fresh-exec stall/kill and the known whatsapp-pair timeout flake under load.
  - What landed: `crates/radiobox-orchestrator/src/http/listen/turn_decision.rs` holds the pure `decide_strip` (wake-phrase strip → `Stripped` / `CourtesyKeepRaw` / `ShortCircuit{marker}` / `Unstripped`), `decide_non_speech` (scrub → `ShortCircuit{marker}` / `Route`) and `should_reprompt` (moved from `mod.rs`), with the `stripped_empty` / `non_speech_discarded` markers as constants. `post_listen` now enacts these; logging, the late-boop short-circuit and routing are unchanged. Table tests in `turn_decision_tests.rs`; the `tests/http_listen*.rs` oracle is untouched.
  - Loop verification of the same code before the flake: mutation test all red, critic panel 0 confirmed findings across both rounds.
  - Seam 1 done: `make deploy-vm` (ok=163 failed=0) then `make test-all` EXIT=0 on 2026-09-23. Next: seam 2, follow-up resolution.

- 2026-09-23 (scratch-loop, opus-implementer + adversarial-critic): **seam 2 (follow-up resolution) landed.** The follow-up resolution decisions are now pure functions in `crates/radiobox-orchestrator/src/http/listen/turn_decision.rs`: `decider_label(pre, &decision)` (None when a pre-check short-circuited, so the decider never ran); `follow_up_action_label` (moved from `follow_up.rs`); `decide_follow_up_close(&action) -> Option<FollowUpClose>` (for Stop/Dismiss/Courtesy: record-stop vs spoken ack — "Okay." only for dismissal — the `outcome` span attribute, only "courtesy", and the response label; Discard and Run cases → None); `decide_keep_listening(deadline, now) -> Expired | Remaining(ms)` with `now` injected. `follow_up.rs` enacts them: the three Stop/Dismiss/Courtesy branches merged into one branch with the same call order (record stop / speak ack → `close_follow_up` → `complete` → optional outcome attr → end span); span attributes and response bodies unchanged. Run branches, epoch write-back, the `mod.rs` call site and the `tests/http_listen*` oracle untouched. Reused `window_effect` / `decide_command_arm` rather than copying.
  - Tests added: `http::listen::turn_decision_tests::{decider_label_table, follow_up_action_label_table, follow_up_close_table, keep_listening_table}`. Mutation test: 4 mutations, all red. Gate: `make test-local` EXIT=0.
  - Deferred: the `source == "follow_up"` + `live_follow_up` check at `mod.rs:455` stays inline (a single `if`; extracting it would only add a tautological test). `make test-all` not run (needs deploy-vm) — owed at the final gate. Review note: table tests cannot catch wiring slips in the async handler (e.g. dropping `close_follow_up`) and nothing asserts span attributes; attribute set compared by hand, unchanged.

- 2026-09-24 (scratch-loop, opus-implementer + adversarial-critic): **seam 3 (Ok/Err shaping) landed.** `turn_decision.rs` gains `decide_ok_plan(is_follow_up_turn, has_follow_up, has_confirmation, is_courtesy) -> OkPlan {opening_window, complete_listen, speak: OkSpeech, outcome_attr}`, `is_no_route_message` (the "did not pick any tool" check, which was duplicated in `mod.rs` and in `suppress_wakeword_no_toolcall_error`) and `decide_no_route_response(has_existing_error_tts, should_speak) -> NoRouteResponse` with `.label()` for the `no_route_response` attr. `post_listen`'s Ok/Err branches enact these. Call order, span attrs, bodies and statuses are unchanged; the implementer listed them before and after, and the critic walked all 16 Ok and 4 no-route combinations. The routing choice stays inline, because its only pure part is `turn_epoch > 0` (same reasoning as the seam-2 deferral). The real-error path was already straight-line and is unchanged.
  - Tests: `ok_plan_table`, `no_route_message_table`, `no_route_response_table` in `turn_decision_tests.rs`. The implementer ran 7 mutations and all went red. The critic found one gap: no row covered "prompt beats confirmation", and the http_listen oracle can't reach that combination because of the `debug_assert!`. The `(false, true, true, false)` row was added, and its mutation (confirmation checked first) was confirmed red. `http_listen*` oracle untouched and green. `make test-local` EXIT=0.
  - Next: seam 4 (activation recording + epoch bookkeeping as an enacted action list), then `make deploy-vm` + `make test-all` for seams 2–4.

- 2026-09-24 (scratch-loop, opus-implementer + adversarial-critic, one retry): **seam 4 (trailing bookkeeping) landed.** `turn_decision.rs` gains `turn_ending(TurnEndingKind) -> TurnEnding {end_listen: EndListen, mark: Option<TurnOutcome>, activation: Outcome}` across all 7 endings (empty short-circuit ±reprompt, validation, ASR unavailable, coalesced, Ok, no-route, real error). `EndListen` is WithToken / Untokened / ByErrorFinalizer (`finalize_listen_error` completes) / Deferred (reprompt, follow-up duck-hold, coalesced). `mod.rs` enacts each ending through an `end_listen` helper. Ok's `complete_listen` comes from seam 3's `OkPlan`. The order of calls at each site is unchanged; the implementer listed each site's calls before and after, and the critic checked them.
  - **Deviation from the decision, accepted knowingly:** this is a pure *what* per ending, not an ordered, enacted action list. Each ending orders its effects differently relative to `recv_span.end`, speech and `finalize_listen_error`, so a list would need async steps, which is the contrived case the decision said not to force. There is also no shared struct for the 16-argument `record_listen_activation`, because only turn_id, started_at and wake_confidence are common to every site.
  - **Ok-branch evaluation moved:** `outcome_for_listen` now runs before `attach_tts_diagnostic` / `attach_follow_up_signal`. The result is the same, since it reads only `result.state` and neither mutator writes it. `ok_mutators_do_not_change_the_activation_outcome` (follow_up_signal_tests.rs) pins this, and a mutation that writes `state` goes red.
  - **Retry (critic round 1, 4 minors):** `debug_assert!`s make the unread table fields binding: `mark.is_none()` at the pre-router sites and `end_listen == ByErrorFinalizer` at both finalizer sites. The new `tests/http_listen_turn_endings.rs` is added without editing the oracle. It asserts the activation outcome for no-route (`refused`), a real routed error (`error`) and ASR unavailable (`error`), plus a real HTTP-level coalesce that leaves the listen window uncompleted, with a control that shows `complete` would unpause. Four wrong-`TurnEndingKind` driver mutations all went red.
  - Tests: `turn_ending_table` (24 mutations, all red). The existing `http_listen*` suite is untouched and green. `make test-local` EXIT=0 both rounds.

- 2026-09-27 (Claude): **final gate green, item closed.** `make deploy-vm` (VM images rebuilt from f441a866) then `make test-all` EXIT=0: local leg incl. all tripwires, VM verification probes, play/stop fixture e2e, follow-up window classes, wake-word e2e, resolver Tier-1 RSS live integration. This run also gated the 08/09 seams landed the same day. Remaining from the original note, deliberately out of scope here: `on_demand.rs::execute` (resolver race + spawned TTS interstitial) still has no pure core — a follow-up seam if it is ever touched.
