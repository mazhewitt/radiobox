# Bug: answer to "what would you like to play?" is dropped silently

Status: ready-for-agent (code landed 2026-11-12; Pi deploy + human check outstanding) — was: ready-for-agent (refined 2026-11-11, Maz — **rule 1: a reply to an open question is its answer; rule 2 (narrowed): an answer or confident route that then fails speaks, unplaceable replies stay a silent discard**; see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: medium
Reported: 2026-10-10
Reporter: mazda (prod incident, turns `5bf83b24-1568-4e0c-bb59-ed0f8a950f02` → follow-up `526a94ac-31ce-4585-b470-b9bac03d733d`)

## Symptom

1. 16:30:20 wake. No speech, so the boop played; then "play." was captured.
   It routed to `bbc` (classifier 0.999). Scoped intent `voice.intent ok=false`
   (773 ms), yet `orch.recv via=llm` and `orch.tts.confirm` 4.6 s: the box
   asked a clarification. The satellite armed `follow_up kind=clarification
   window_ms=10000 epoch=41`.
2. 16:30:31 follow-up captured "from our own correspondent." It routed to
   `bbc` (classifier 0.995). Scoped intent `ok=false` (2.5 s). `orch.recv`
   attrs: `follow_up="kept_listening"`, `follow_up_action="run_command"`,
   `follow_up_decider="unrelated"`, **`pending_kind="repeat_that"`**,
   `rounds_used=0`. There was no TTS span, nothing played, and the satellite
   logged `follow_up.discard — re-arming` and then `follow_up.timeout`.

The user answered the question and got silence.

## Open questions (diagnose before deciding a fix)

- Why is the orchestrator's pending follow-up `repeat_that` when the satellite
  armed `clarification`? Did the "play." turn record the wrong pending kind?
- Why did the decider call a programme name "unrelated" to "what would you
  like to play?"? The pending kind was `repeat_that`, so it probably never saw
  a clarification.
- With `run_command`, why did a scoped-bbc LLM failure (`voice.intent
  ok=false`) end in `kept_listening` with **no** spoken outcome? A failed
  command should not be silent.
- Separately: why does the scoped bbc LLM return no tool call for "from our
  own correspondent." (a bare programme name with a leading "from")? Turn
  02's "play from our own correspondence" worked, so it may be the missing
  verb.

Evidence: Loki `{unit=~"radiobox-(orchestrator|wakeword).service"}`,
2026-10-10 16:30:20–16:30:40 UTC, or join on the two turn_ids in the span
archive.

## Comments

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic)

Implemented rule 1 and rule 2. An open-prompt reply re-enters the asking skill (`decide_command_arm` -> AnswerOpenPrompt) and acted-on failures speak once.

Critic's major finding (fixed): rule 1 retried any failed first pass. A bare reply the bbc skill extracted, sent to the resolver and lost on a 404 was re-entered as "play <reply>", making two resolver `/play` calls and speaking the failure twice. Now `follow_up::RoutedDispatch { Ran, NoTool, Failed }` sorts the first result. NoTool is only a silent `Internal` failure with no tool, no `existing_error_tts` and no `confirmation_tts`. Everything else is Failed. `decide_command_arm(pending, reply, routed: Option<(&str, RoutedDispatch)>)` maps only `(asking skill, NoTool)` on an open prompt to AnswerOpenPrompt; Failed maps to FailAloud, which keeps the skill's own spoken error. The executor in `http/listen/follow_up.rs` passes `RoutedDispatch::of(&rr.result)`. Stale executor-contract doc comment in `skills/mod.rs` updated.

Tests (failing first): tests/http_listen_follow_up.rs::an_open_prompt_answer_extracted_first_time_that_is_not_found_is_not_retried (was red with two `/play` calls, now one `/play` and one spoken failure); src/follow_up_tests.rs::an_open_prompt_answer_that_failed_for_real_is_not_re_entered; src/follow_up_tests.rs::routed_dispatch_no_tool_is_only_a_silent_toolless_internal_failure; existing decide_command_arm tests moved to the new signature. Spec delta (openspec/changes/follow-up-open-prompt-answer) says a reply the skill already acted on and that then failed is never re-entered, with a scenario; `openspec validate --strict` passes.

Mutation test: 3 mutations inside the diff, all red. Gate: `make test-local` exit 0. Critic findings rebutted: none. Deferred: Spotify `resume.rs` open prompt not widened; Pi deploy and the human check below.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Diagnosis (code read, 2026-11-11)

The open questions above are answered:

- **`pending_kind="repeat_that"` is correct, not a mismatch.** `RepeatThat` is the orchestrator's
  *open* clarification kind ("What would you like to play?"), built by `bbc_clarify_outcome`
  (`crates/radiobox-orchestrator/src/skills/bbc.rs` ~620). The satellite's `kind=clarification` is
  the window type. They agree.
- **Why the answer was called "unrelated":** for an open prompt the decider's menu has only
  `command` ("a complete, self-contained command") and `unrelated` (`build_decider_prompt`,
  `follow_up.rs` ~575). There is **no answer option for an open question**, and `classify` discards
  an `answer` on an open prompt (`follow_up.rs` ~414). A bare programme name is not a complete
  command, so it became `unrelated`. The only open-prompt shortcut is live stations
  (`claims_live_station`, `follow_up.rs` ~558).
- **Why it was silent:** `unrelated` falls through to the class-2 command arm (`RunCommand`).
  The picker routed to `bbc`, but scoped extraction of "from our own correspondent." (no verb)
  returned no tool. The open-mic guardrail (`decide_command_arm` → `CommandArmAction`) then
  **discards by design**: no speech, window held to its deadline (`FollowUpAction::Discard`). So the
  silence is the guardrail working as written; the defect is that a genuine answer never reaches
  the skill as an answer.

### Decisions (Maz)

1. **Rule 1: a reply to an open question is treated as its answer.** In an open (`is_open()`)
   window, a reply that is not stop/dismiss/courtesy (pre-checks unchanged), and that the picker
   does **not** confidently route to a *different* skill, re-enters the skill that asked
   (`pending.skill`) framed as that skill's request. For `bbc`, that means dispatching as if the user had
   said `play <reply>`. A reply that *is* a full command for another skill ("what's the weather")
   still goes to that skill through the command arm.
2. **Rule 2 (narrowed): a follow-up the box acted on never fails silently.** If the reply was
   treated as an answer (rule 1) or confidently routed through the command arm, and the skill then
   fails (no tool, not found), speak: **"Sorry, I couldn't find that."** A reply the box can't place
   (picker unsure, cross-talk) stays a **silent discard** with the window held open, exactly as
   today. The open-mic guardrail is deliberate and stays.

### Scope (one unit, orchestrator)

1. **Failing test first** (the follow-up / `http_listen` test surface): a `bbc` open clarification
   pending, reply transcript `from our own correspondent.` → the bbc skill is dispatched with the
   reply as the play request (assert on the resolver call, using `resolve::contracts::contract(...)`
   fixtures, never hand-typed bodies), and the turn ends `run_answer`, not `kept_listening`.
2. **Implement rule 1** with the least new LLM surface. Preferred: deterministic. After the
   pre-checks, for an open prompt, if the picker does not confidently claim a different skill, run
   `pending.skill` with the reply as the request. Avoid adding an `answer` token to the decider's
   open menu unless the deterministic route can't express it (memory: decider wording changes flip
   temp-0 gemma classifications). Keep `rounds_used` / the one-hop rule: the re-dispatch runs under
   `is_follow_up`, so it can't open a second window.
3. **Implement rule 2:** on the rule-1 path and the confident command-arm path, a skill failure
   speaks "Sorry, I couldn't find that." and closes the window (state-aware `complete`, so ducked
   playback resumes). The guardrail's discard paths stay silent.
4. **Tests:**
   - rule 1: incident reply → bbc answer; "play from our own correspondent" → same; "what's the
     weather" in the bbc open window → weather (different skill wins); "stop" / "no thanks" →
     pre-check paths unchanged.
   - rule 2: answer path + resolver 404 → spoken "Sorry, I couldn't find that."; cross-talk reply
     the picker is unsure about → silent discard, window held (this pins the guardrail).
   - closed prompts (`WhichStation` / `WhichProgramme` / `PickFrom`) unchanged.
   - Mutation-check: removing the rule-1 branch reds the incident test; making the discard path
     speak reds the cross-talk test.
5. **Spec:** the `continued-conversation` (or follow-up) spec describes open-prompt handling and the
   guardrail. Update it via a small OpenSpec change (MODIFIED requirement + the scenarios above).
   Diff `openspec/specs/` after archiving (memory: the archive CLI can regress prose).
6. **Spotify:** `skills/spotify/resume.rs` (~105) also builds an open `RepeatThat` prompt. Apply rule 1
   there only if it falls out of the same code path; otherwise note it in Comments, don't widen scope.

### Not in scope

- Point (iii) above (scoped bbc extraction of a verb-less name as a *fresh* wake command). Re-check
  after this lands; file separately only if it still matters.

### Human check after the Pi deploy

"Hey Jarvis, play." → "What would you like to play?" → "From Our Own Correspondent." plays it.
A made-up name in the same window → "Sorry, I couldn't find that."
