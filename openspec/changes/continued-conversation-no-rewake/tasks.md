> **Gated.** The satellite-touching work (Group 4, the satellite half of Group 5, the
> satellite fixture 8.3, the satellite tests 10.8, and the VM e2e 11.2) is gated on the
> wake-loop dispatch-path refactor (`.scratch/wake-loop-four-dispatch-paths-refactor/`) —
> the no-wake window is a new path through that loop and would otherwise rebase onto a
> moved loop. The orchestrator work (Groups 1–3, 6, 7, the orchestrator fixtures 8.1–8.2,
> and the offline matrix/races in Groups 9–10) can start now: Change 1 is archived.
>
> **Build order within the orchestrator work:** Group 8 (fixtures) first — Groups 9–10 are
> unmaintainable without the shared state builder + deterministic decider/picker fakes.
>
> **Satellite ordering (critic SA2 / Blocking-4).** The satellite no-wake path (Group 4)
> MUST NOT be deployed before the Group 3 orchestrator routing lands. Until Group 3, a
> `source=follow_up` reply flows through `post_listen` as an ordinary turn — it could open
> a second window (one-hop violation), escalate to the aggregator (the no-aggregator-net
> violation, spec `continued-conversation` §"command that cannot be confidently routed"),
> or write a stray coalesce echo. Group 3.6 plugs the gate at the `source` field already
> parsed in `http/listen.rs`. So Group 4 is gated on BOTH the wake-loop dispatch-path
> refactor AND Group 3 (orchestrator).

## 1. Activate the dormant Conversation fields (mac-studio, orchestrator)

- [x] 1.1 Expand `Clarification` in `conversation.rs` from the `{ prompt }` placeholder to the full payload (`skill`, `kind: ClarificationKind`, `candidates`, `original_query`, `prompt_spoken`, `rounds_used`); add the `ClarificationKind` enum (`WhichStation | WhichProgramme | PickFrom | RepeatThat`) and a `Candidate` type
- [x] 1.2 Add `Conversation` methods to open a follow-up (`set pending + deadline`, `phase → AwaitingFollowUp`) and to close it (clear `pending`, `phase → Idle/Active`), all under the existing single lock domain; remove the `#[allow(dead_code)]` from `pending`/`phase`/`deadline`/`Clarification` as each becomes live
- [x] 1.3 Unit test: opening a follow-up sets `pending = Some` ⇔ `phase == AwaitingFollowUp`, and closing clears both atomically; a superseding wake (new session, epoch++) clears an open follow-up (barge-in over a pending question)

## 2. Per-skill follow-up contract (mac-studio, orchestrator)

- [x] 2.1 Add `follow_up: Option<FollowUp>` to `SkillOutcome` (`crates/radiobox-voice/src/skill.rs`), where `FollowUp { window_ms, clarification }`; default `None` in `SkillOutcome::no_match` and everywhere a skill returns success today (behaviour-preserving — no existing skill opts in)
- [x] 2.2 Router: on a `Some(follow_up)` outcome, set `pending`/`deadline`/`phase`, speak `prompt_spoken`, and include `expecting_followup=true` + `followup_deadline` in the response the satellite reads
  - NOTE: contract decided as `expecting_followup: true` + `followup_window_ms` (a **duration**, not an absolute deadline) — orchestrator and satellite keep independent monotonic clocks, so the satellite localizes its own deadline. The orchestrator keeps its own `Instant` deadline on the `Conversation`. Group 4.x wording (`followup_deadline_ns`) to be reconciled to `followup_window_ms` when the satellite lands.
- [x] 2.3 Failing test first: a skill returning `follow_up: Some(..)` drives the router to open the window (pending populated, response carries `expecting_followup`); a skill returning `None` leaves `phase` unchanged (regression guard for every existing skill)
  - Pure response-shaping seam (`attach_follow_up_signal`) unit-tested here. The full skill→router→open-window integration assertion is realized in 6.3 (BBC consumer) and Group 9 (matrix on the Group 8 seam); the `None`-leaves-phase-unchanged regression is held by the existing corpus/router suites (every real skill returns `None`) + the conversation construction-inert guard.

## 3. ContinueConversation skill + follow-up routing (mac-studio, orchestrator — speech-understanding)

> **Group 3 status (this session): the DECISION ENGINE is complete + tested; the
> `/listen` EXECUTOR wiring remains.** All routing/guardrail logic lives in the new pure
> module `crate::follow_up` (`precheck`, `classify`, `decide_command_arm`, `window_effect`,
> the `FollowUpDecider` trait + `GemmaDecider`, `parse_decision`), with 16 unit tests
> covering matrix cells 9.2–9.8 and 10.5. The `SkillRouter::route_picker_only` seam (claim
> + picker, NO aggregator) implements the open-mic guardrail at the router. What remains is
> the integration glue in `http/listen.rs`: the `source=follow_up` branch that looks up
> `pending` (10.1/10.2 deadline + None handling), calls the decider, and EXECUTES each
> `FollowUpAction` (Stop / Dismiss / RunAnswer→re-enter `pending.skill` / RunCommand→
> `route_picker_only`+`decide_command_arm` / Discard) with the conversation transition from
> `window_effect`. That glue is integration-test-driven (stubbed Ollama) and lands with
> Group 6 (the BBC consumer is its first real exerciser).

- [x] 3.1 ASR-first pre-check (`follow_up::precheck`) — stop tested before dismissal; `stop`/`cancel` are the source-independent stop class (NOT dismissals, NOT sent to the decider); dismissal set is `nothing/no/nope/not that/never mind/forget it/leave it/don't worry`. (Executor calls it on the `source=follow_up` branch — pending Group 6 integration.)
  - **Source-independent stop / playback-control**: a bare stop/cancel → `PreCheck::Stop` → `FollowUpAction::Stop` (stop ducked playback + close window). EXECUTOR wiring remains.
  - **Pure dismissal** (class 1): → `PreCheck::Dismissal` → `FollowUpAction::Dismiss` (close + brief ack). EXECUTOR wiring remains.
  - Only `Continue` reaches the decider (3.2). ✓
- [x] 3.2 Decider built as `follow_up::GemmaDecider` (impls the `FollowUpDecider` seam) — ONE narrow constrained `chat_text` call, **decider not extractor** (prompt forbids tool calls/arg extraction; `FollowUpDecision` has no tool/args variant). Output `answer:<id>` (closed prompt only) | `command` | `unrelated`, parsed by `parse_decision` (strips nvfp4 fences). Built as a free module function rather than a registered `ContinueConversation` skill — it is state-invoked from the `source=follow_up` branch, never picker-advertised/regex-claimed, so a Skill impl would add registry ceremony for no routing benefit. EXECUTOR invocation remains (Group 6).
- [x] 3.3 Route the decision — DECISION (`follow_up::classify`) + EXECUTOR both DONE. The `source=follow_up` branch in `http/listen.rs` runs precheck → decider → classify, then executes: Stop (UserStopped + close + complete-no-resume), Dismiss (ack + close + complete-resume), Discard (`follow_up_keep_listening` — window stays open, duck held, satellite re-arms for remaining window), RunAnswer (`begin_follow_up_turn` + `dispatch_to_skill(pending.skill, candidate)` → fall through to shared Ok/Err), RunCommand (`route_picker_only` + `decide_command_arm` → run or keep-listening). Direct integration test lands with Group 6 (BBC) / Group 9.
- [x] 3.4 Open-mic guardrail — **picker-confident-or-discard, NO aggregator net**: `follow_up::decide_command_arm(picked, scoped_produced_tool)` returns `Run` only when both hold, else `Discard`; `SkillRouter::route_picker_only` runs claim+picker and returns `None` on InvalidResponse/aggregator-choice (never the fallthrough). Unit-tested (9.4/9.5/9.6). EXECUTOR consumes both. (Router-level integration test of `route_picker_only` lands in Group 9.)
- [x] 3.5 DONE — `follow_up::window_effect` + `command_arm_window_effect` (the RunCommand-discard override); executor applies via `begin_follow_up_turn` (RunAnswer/RunCommand-Run: epoch++/same session/close) / `close_follow_up` (Stop/Dismiss) / no-op (Discard — round NOT consumed). Open/closed answer-space keyed off `pending.kind` in `classify`.
- [x] 3.6 One-hop DONE — the Ok-branch `opening_window = !is_follow_up_turn && follow_up.is_some()` gate suppresses a second window when the turn itself arrived via the follow-up window; that turn `complete`s (restores duck) instead of holding it.
  - DESIGN CLARIFICATION (critic SA5/OoS1): for the first cut (cap = 1) the one-hop is enforced by the **`source=follow_up` flag at the open site** (`is_follow_up_turn` ⇐ `follow_up_route.is_some()`). It does NOT rely on incrementing `rounds_used`: `begin_follow_up_turn` clears `pending` (where `rounds_used` lives), so there is no surviving counter — and none is needed for cap=1. `Clarification.rounds_used` stays a forward-looking/diagnostic field for Change 3's multi-round picker-with-prior. (For a future >1 cap, move the counter onto `ConversationState`.)
- [x] 3.7 TDD tests — pure-logic seams (19 `follow_up` unit tests: precheck ordering, parse incl. nvfp4 prose/fences/spacing, each classify arm, command-arm guard, window effects, decider-contract) PLUS executor integration (`tests/http_listen_follow_up.rs`: live-window gate → decider → Discard keep-listening; `source=follow_up` with no window → ordinary). Deeper RUN-path integration (class-2/3 actually playing) lands with Group 6 (BBC) + Group 9.
  - Critic (executor pass) BLOCKING all fixed: stale `turn_epoch` after `begin_follow_up_turn` (now reassigned + `begin_resolving` called for the follow-up turn); skill-missing RunAnswer early-return now `complete`s (no stuck duck); TOCTOU on the 3-call gate replaced by atomic `Conversation::live_follow_up()`; expired-deadline Discard now closes+restores instead of re-arming 0 ms; `dispatch_to_skill` no longer pollutes picker analytics (route_path `Claimed`, no `picker_pick`); executor now has integration tests. Deferred-with-reason: SA3 (mark_turn_outcome-after-complete race) is pre-existing on all turns; SA4 (span `session_id` vs bumped epoch) tracked on 7.2; SA5 (Piper-before-complete on Dismiss) pre-existing ordering, audio-QA note.

## 4. Satellite no-wake capture path (satellite — wake-word-loop) — GATED on dispatch-path refactor

- [ ] 4.1 Mirror `expecting_followup: bool` + `followup_deadline_ns` from the dispatch response in `wakeword.py`
- [ ] 4.2 In `run_loop`, when the dispatch response carries `expecting_followup` and `now < followup_deadline`, re-arm a VAD-endpointed capture WITHOUT OpenWakeWord; dispatch a captured reply to `/listen` with `source=follow_up` and the originating epoch. The window spans MULTIPLE captures until the deadline: re-arm again whenever the response keeps `expecting_followup=true` (a cross-talk discard keeps the window open — see design.md "Window lifetime")
- [ ] 4.3 Close conditions: stop re-arming when the response carries `expecting_followup=false` (a resolved/dismissed/stopped reply — back to wake-listening) OR `followup_deadline` passes with no speech (report a follow-up timeout, back to wake-listening). A `source=follow_up` dispatch whose response resolves NEVER itself starts a fresh window (one hop)
- [ ] 4.4 Satellite tests (mocked orchestrator HTTP, fixture WAVs — TEST_STRATEGY layer 2; extend `test_wakeword_*.py` `_OneShotWakeModel`/fixture harness per 8.3): (a) mirror set → re-arms a no-wake capture and dispatches `source=follow_up` + the epoch (assert `source` is `follow_up`, NOT `wakeword`); (b) response `expecting_followup=true` re-arms again within the same deadline (multi-capture); (c) response `expecting_followup=false` returns to wake-listening; (d) no speech before the deadline → timeout + wake-listening; (e) a wake phrase spoken into the window is captured as audio and dispatched as `source=follow_up` (OWW not concurrent in the first cut — re-wake handled orchestrator-side via wake-strip)

## 5. Follow-up window reuses the duck (satellite + orchestrator — audio-duck-on-wake)

- [ ] 5.1 Hold the existing wake duck open across the clarifying prompt + the re-armed capture instead of restoring then re-ducking; restore once on follow-up close (resolve, timeout, or supersede)
  - ORCHESTRATOR HALF DONE (during the Groups 1–2 critic pass): `http/listen.rs` now skips `complete()` when a follow-up opens (holds the listen token + duck), and `end_listen_inner` restores the duck + closes the window exactly once on the resolving reply's `complete` / `/listening/cancel` / watchdog backstop. Remaining for Group 5: the satellite-side hold across the re-armed capture (gated) and the 5.2 duck-no-bump test (needs the Group 8 ServerState fixture; the `end_listen_inner` window-close backstop test also lands here/Group 9).
- [ ] 5.2 Test: the duck is not restored-and-re-ducked between the original turn and the follow-up capture (no audible playback bump mid-conversation), and IS restored exactly once when the follow-up closes

## 6. First consumer — BBC clarify-on-failure (mac-studio, orchestrator)

- [x] 6.1 Implemented in `skills/bbc.rs` as `extract_bbc_resolved` (chat→command→resolve, keeping the typed `VoiceError`) + `is_recoverable_clarify` (`NoToolCall`/`BadArgument`/`MissingArgument`/`UnresolvedEntity`) + `bbc_clarify_outcome` → `follow_up: Some(..)`. `extraction_error_to_skill_failure` preserves the prior terminal mappings.
  - DEVIATION (recorded): all recoverable BBC failures use `kind: RepeatThat` (OPEN prompt — "I didn't find that BBC content. What would you like to play?"), NOT `WhichStation`. A closed `WhichStation` would need a curated candidate set, which BBC has no source for in v1; an open prompt with no candidates is the proposal's actual wording and avoids the closed-kind-no-candidates trap (would discard every answer). `WhichStation`-with-candidates is a future refinement when BBC exposes a station list.
- [x] 6.2 `BbcSkill::dispatch` routes the recoverable-failure path through the clarify branch, gated `!ctx.is_follow_up`; on a follow-up turn (`is_follow_up`) a second recoverable failure returns the terminal error via `extraction_error_to_skill_failure` (no second window — one-hop). Clarify only fires on the PICKER-routed path (`BbcSkill::dispatch`), as designed; the aggregator-fallthrough path (`llm_fallthrough::dispatch_resolved` → `dispatch_*`) is unchanged.
- [~] 6.3 Unit tests added (`bbc::tests`: `is_recoverable_clarify` coverage, `bbc_clarify_outcome` open-window shape, `UnresolvedEntity`→`UnknownEntity` terminal, non-VoiceError→Internal). Reply-side end-to-end (open→`source=follow_up` reply) covered by `tests/http_listen_follow_up.rs`. The full picker→bbc→window→reply→play e2e (needs skill-picker on + a path-aware Ollama stub, or real Gemma) is a **Group 11 VM scenario (11.2 a/b)** — deferred there rather than building an elaborate dual-response stub offline.
  - Critic (Group 6 pass) dispositions: (#1, FIXED) the `voice.intent` span now ends on the CHAT result only (`resolve_from_chat` splits chat from command/resolve) — prior span semantics preserved. (#5, VERIFIED) `tool_call_to_command` returns `anyhow::Result` and emits `VoiceError::BadArgument`/`MissingArgument`, so `?` keeps them downcastable and `is_recoverable_clarify` catches them (no recoverable→terminal leak). (#2) aggregator-fallthrough path (`dispatch_*`) is unchanged — clarify is picker-path-only, by design. (#6) `tool: None` clarify outcome flows through the activations writer like `no_match` (handled). (#7) no double-speak (clarify sets `confirmation: None`; the executor speaks `prompt_spoken` only when `opening_window`). RECORDED JUDGMENT CALLS: (#3) the open-prompt happy path ("Radio 4" answering the BBC prompt) depends on the decider classifying a bare station as `command` (then `route_picker_only`→bbc regex-claims it) — robust enough for v1 but the reason `WhichStation`+candidates is the more reliable future design; validate at Group 11. (#4) a failed follow-up COMMAND keeps the SAME window open until its deadline (`keep_listening`) rather than terminating immediately — no new window (one-hop honored), bounded by the ~10s deadline, arguably better UX; a stricter "terminate on 2nd failure" reading would close+speak the terminal error instead.

## 7. Disengagement + observability

- [x] 7.1 Disengagement: the two distinct closes are implemented in the executor — an explicit dismissal (class 1) closes with the brief canned ack (`dispatch_confirmation("Okay.")`); EVERY other close path (Discard expiry, Stop, supersede, timeout) is silent (no TTS/chime). NOTE: the orchestrator-side *prompt* restore-on-timeout (no speech at all → satellite stops re-arming) depends on the satellite signaling deadline-expiry (GATED Group 4); until then the listen-watchdog is the duck-restore backstop, and `follow_up_keep_listening` closes+restores if the deadline passed mid-resolve.
- [~] 7.2 Basic span attrs added in the executor (`recv_span` gets `source=follow_up` + `follow_up_action`, and `follow_up=kept_listening`/`expired` on the keep-listening path). REMAINING: join `pending.kind` / `rounds_used` to the spans, and fix the `session_id`-derived-from-epoch divergence below.
  - ALSO (critic OoS1): `http/listen.rs` currently derives the span `session_id` from `turn_epoch` (they advance in lockstep pre-follow-up). Once a follow-up turn reuses a session under a bumped epoch (Group 3 `begin_follow_up_turn`), `session_id` must be sourced separately (echoed up by the satellite) so session-level trace aggregation doesn't split a clarification round across two `session_id`s.

## 8. Test fixtures & harness (mac-studio + satellite) — build these FIRST

> The matrix in Groups 9–10 is only maintainable if prior states are constructed from one
> shared builder and the decider/picker are deterministic fakes. Real Gemma is NOT used
> for the matrix (it can't be asserted cell-by-cell); it appears only in Group 11 e2e.

- [x] 8.1 `make_window_awaiting_followup(pending, epoch, deadline)` builder added to the `conversation.rs` test harness — places a `Conversation` in `AwaitingFollowUp` with caller-specified `pending` (kind/candidates/rounds_used), `epoch`/`session` (replayed `begin_turn`), and a live-or-expired `deadline`. Two tests pin it (incl. the expired-deadline 10.2 setup).
- [x] 8.2 Decider seam = the `follow_up::FollowUpDecider` trait (tests supply a fake `decide()`; the pure `classify` already takes `Result<FollowUpDecision, DeciderError>` directly, so most matrix cells need no async fake at all). Stub picker / scoped-dispatch determinism for the `command` arm is provided by `decide_command_arm(picked, scoped_produced_tool)` as pure inputs (unit-tested) + the existing `StubSkill`/`build_picker` harness for the `route_picker_only` router-level test (Group 9).
- [ ] 8.3 Satellite: extend the `test_wakeword_*.py` `_OneShotWakeModel` / fixture harness with a helper that sets the reflex mirror (`expecting_followup`, `followup_deadline_ns`) and feeds a follow-up WAV with no wake, plus a scripted mocked-orchestrator response (`expecting_followup` true/false), so Group 4 tests assert dispatched `source`/epoch and re-arm behaviour deterministically

## 9. Routing & state matrix (mac-studio, offline, deterministic — TEST_STRATEGY layers 1–2)

> Table-driven over (`pending.kind`) × (decider output) × (picker outcome on the `command` arm). Each cell asserts BOTH the routing (what ran / nothing ran) AND the resulting `Conversation` state (epoch, session_id, rounds_used, pending, phase, deadline, window open/closed). All built on the Group 8 fixtures.
>
> **COVERAGE STATUS.** The DECISION half of every cell is covered offline by the
> `follow_up` pure-function tests + the conversation entity tests; the "nothing ran / window
> stays open" cells are also covered by `tests/http_listen_follow_up.rs`. The cells whose
> assertion is "a skill ACTUALLY ran and played" (9.1, 9.4) need a live picker + scoped
> dispatch (a path-aware Ollama stub or real Gemma) and are deferred to **Group 11 VM**.
> Marked per-cell below: [x] = covered offline; [~] = decision covered, execution at Group 11.

- [~] 9.1 closed `WhichStation` + decider `answer{valid id}` → originating skill runs — DECISION covered (`classify_valid_answer_on_closed_prompt_runs_originating_skill` → `RunAnswer{skill,candidate}`; state transition = `begin_follow_up_turn` test); EXECUTION (skill actually plays) at Group 11.
- [x] 9.2 closed + `answer{id NOT in candidates}` → discard — `classify_answer_id_not_in_candidates_is_discarded`.
- [x] 9.3 open `RepeatThat` + `answer{…}` → discard — `classify_answer_on_open_prompt_is_discarded`.
- [~] 9.4 `command` + picker Picked + scoped complete → runs — DECISION covered (`decide_command_arm(true,true)=Run` + `command_arm_window_effect(Run)=ResolveNewTurn`); EXECUTION at Group 11.
- [x] 9.5 `command` + scoped `NoToolCall` → DISCARD (no aggregator) — `decide_command_arm(true,false)=Discard`; `route_picker_only` returns `Some(Err)`.
- [x] 9.6 `command` + picker `InvalidResponse` → DISCARD — `decide_command_arm(false,_)=Discard`; `route_picker_only` returns `None` on InvalidResponse/aggregator.
- [x] 9.7 `unrelated` → discard, window open — `classify_unrelated_is_discarded` + integration `follow_up_unrelated_reply_keeps_window_open`.
- [x] 9.8 decider-contract — `decider_decision_carries_no_tool_or_args` (type-level, no tool/args variant) + answer-id constrained in `classify`.
- [x] 9.9 multi-capture / discard doesn't burn the round — `window_effect(Discard)=Leave`; builder + `begin_follow_up_turn` tests show resolve consumes, discard doesn't.

## 10. Races, failure-safety & conflicts (mac-studio + satellite, offline)

- [x] 10.1 `source=follow_up` with `pending == None` → ordinary — integration `follow_up_source_with_no_open_window_is_ordinary` (the `live_follow_up()` gate returns `None`).
- [x] 10.2 deadline already expired → window-closed — `live_follow_up()` returns `None` for a past deadline (`builder_supports_an_expired_deadline`); mid-resolve expiry handled by `follow_up_keep_listening`.
- [x] 10.3 stale-epoch reply → dropped — the open-site epoch gate (`open_follow_up_dropped_when_epoch_superseded`) + barge-in clears `pending` so a stale reply finds no window.
- [x] 10.4 barge-in during `AwaitingFollowUp` → new session+epoch, pending cleared — `superseding_wake_clears_open_follow_up`.
- [x] 10.5 decider LLM error → fail-safe discard — `classify_decider_error_fails_safe_to_discard`.

- [x] 10.6 stop/playback-control mid-window → Stop, not dismissal — `precheck_stop_before_dismissal` + `classify_stop_short_circuits_before_decider` (→ `FollowUpAction::Stop`); the executor Stop arm `note_user_stopped` + close (no resume).
- [x] 10.7 dismissal → exactly one ack, no turn — `precheck_dismissals` + `classify_dismissal_short_circuits_before_decider`; the executor Dismiss arm speaks one `"Okay."` and closes (the response carries no `expecting_followup`, so the satellite stops re-arming).
- [ ] 10.8 satellite: cross-talk discard keeps the window open (re-arm) while a resolved reply closes it — GATED (Group 4 satellite). The orchestrator side (keep_listening re-arm signal vs close) is in place; the satellite assertion is gated.

## 11. Live e2e & verification (TEST_STRATEGY layer 5 — real Gemma, spot-check only)

> The matrix is covered offline (Groups 9–10). VM e2e uses REAL Gemma, so the decider is non-deterministic and is only spot-checked on representative paths end-to-end (real duck, real satellite no-wake capture).

- [ ] 11.1 `make test-local` — orchestrator + satellite offline suites green, including Groups 8–10
- [ ] 11.2 Fusion VM (`make test-all`), representative paths: wake → BBC request that fails → spoken clarify prompt → then (a) "Radio 4" plays [class 3]; (b) "play Billie Eilish on Spotify" with no wake word plays Spotify [class 2]; (c) "nothing" acks and stops, nothing plays [class 1]; (d) cross-talk during the window is ignored and the window times out silently [class 4]; (e) re-wake "hey jarvis play …" mid-window resolves as a fresh command [wake-strip → class 2]; (f) "stop" mid-window stops the ducked playback [pre-check]
- [ ] 11.3 Confirm one-hop live: a `source=follow_up` turn that itself would offer a window does NOT open a second one
- [ ] 11.4 `graphify update .` to refresh the knowledge graph after the code lands
