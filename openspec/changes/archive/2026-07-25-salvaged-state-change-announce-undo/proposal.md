# Proposal: announce+undo confirmation for state-changing intents from low-trust extraction

## Why

On 2026-07-24 the box **armed a real 25-minute timer** from a seek request
(`.scratch/voice-reliability/04-state-change-confirmation-gate.md`,
programme root `.scratch/voice-reliability/README.md`):

- F4 `4daae538` 17:58:04 — ASR heard `forward wine, 25 minutes.` (the user
  was asking to skip forward in a programme). The skill picker classified
  it `timer` at **0.9997 confidence** — an uncalibrated number on
  off-distribution (garbled-ASR) text, not a trust signal. `TimerSkill`'s
  own scoped LLM call then fell back to prose-salvage
  (`tool_call.salvaged_from_prose` in `radiobox-voice`'s `ollama.rs`) and
  emitted `start_timer(duration_secs=1500, heard_text='forward wine, 25
  minutes.')`. The timer armed **silently** — no spoken warning of any
  kind.
- The timer chimed at 18:23:12. The user's "Jarvis stop" was eaten by the
  VAD short-command bail (`.scratch/voice-reliability/02-...`, tracked
  separately as F8) — a compound failure that produced the worst UX of the
  day: an unwanted chime the user couldn't silence on the first try.
- F5 `9b6bf646` 17:58:17 — the user's retry, `ford wine, 20 minutes.`,
  failed extraction outright (`ok=false`) and surfaced a spoken error —
  illustrating that this ASR-garbled utterance shape is not rare on this
  transcript.

The voice-reliability programme's cross-cutting design rule
(`.scratch/voice-reliability/README.md`): **every stage must be able to say
"unsure", and unsure degrades to clarification/echo-back — never to a
state-changing action.** Prose-salvage is exactly the low-trust extraction
path the rule is aimed at: it exists as a recovery mechanism for a model
that failed to emit a structured tool call, and today its output is
dispatched with the same authority as a clean, structured extraction.

## Decision

Triage (2026-07-24) considered two shapes and chose the second:

1. *Echo-confirm on salvage* — speak "Starting a 25-minute timer — OK?"
   and require a yes via the existing follow-up-capture window before
   executing. Rejected: adds a mandatory extra turn, and follow-up capture
   is exactly the surface issue 02 shows VAD-bailing on short replies —
   this would trade a silent-arm bug for a probably-never-confirms bug.
2. **Announce + undo** (adopted) — the state-changing action still
   executes immediately (no extra turn, no dependency on follow-up
   capture), but the spoken confirmation for a low-trust extraction is
   replaced with an announce+undo phrasing: "Started a 25-minute timer —
   say cancel to undo." The undo rides the **existing** `cancel_timer`
   path — no new undo machinery.

This keeps the programme rule's spirit (a low-trust extraction must never
be indistinguishable from a confident one) without inheriting the
follow-up-capture failure mode the rejected shape would have pulled in.

### Scope: which intents, which signal

- **Low-trust signal for this change**: `tool_call.salvaged_from_prose` —
  a tool call recovered from `message.content` prose instead of a
  structured `tool_calls` entry (see `ollama.rs::salvage_prose_tool_call`,
  documented as the F4/F5 mechanism above). Surfaced as a `salvaged: bool`
  field on `radiobox_voice::tools::ToolCall`, set by
  `ToolCall::salvaged(...)` at the one call site that recovers prose. The
  field is deliberately generic (not `salvaged_from_prose`) so a future
  retry/fallback extraction path can set it too, without a rename or a
  second flag — no other path is wired up in this change.
- **State-changing timer intents enumerated**: `start_timer` and
  `cancel_timer`. Both are state-changing (arm vs. tear down), but only
  `start_timer`'s confirmation text changes on `salvaged`:
  - `start_timer` — the timer still arms; the confirmation becomes
    announce+undo (`ack_for_set_salvaged`). This is the direct fix for
    F4: an armed timer must never be silent.
  - `cancel_timer` — confirmation is unchanged. Cancelling already
    announces "Timer cancelled" (via `ack_cancelled`), which already
    discloses the state change that just happened; there is nothing to
    warn about arming, and there is no natural "undo an undo" affordance
    to offer. A salvaged cancel is still logged for the audit signal
    below, but its spoken text is untouched.
  - `pause_timer` / `resume_timer` / `extend_timer` / `query_timer` are
    out of scope: `pause`/`resume`/`extend` act on an already-armed timer
    rather than creating new unbounded state, and `query_timer` is
    read-only. Not revisited here per the issue's explicit "do NOT go
    hunting for other paths to wire up now" instruction.
- **Happy path is untouched**: a structured `tool_calls` response — the
  overwhelming majority of turns — produces byte-identical confirmation
  text and canned-WAV selection to before this change. No UX tax on clean
  input.

### Observability

Both the salvage event (`ollama.rs`, already existed:
`tool_call.salvaged_from_prose`) and the state-changing dispatch now log a
matching greppable line, `state_change.salvaged=true`, plus the same flag
on the `voice.intent` span (`state_change.salvaged`), so the nightly turn
audit (`.scratch/voice-reliability/06-nightly-turn-audit.md`) can count how
often a low-trust extraction reached a state-changing timer action.

## What Changes

- `crates/radiobox-voice/src/tools.rs`: `ToolCall` gains a `salvaged: bool`
  field (`Default`-derived) plus `ToolCall::new`/`ToolCall::salvaged`
  constructors.
- `crates/radiobox-voice/src/ollama.rs`: `salvage_prose_tool_call` now
  constructs `ToolCall::salvaged(...)`; the structured `tool_calls` parse
  path constructs `ToolCall::new(...)` (`salvaged = false`).
- `crates/radiobox-orchestrator/src/timer/ack.rs`: new
  `ack_for_set_salvaged(duration) -> Ack` — always `Ack::Speak` (Piper;
  no canned WAV for this wording), "Started a `<duration>` timer — say
  cancel to undo."
- `crates/radiobox-orchestrator/src/skills/timer.rs`: `dispatch_timer` and
  `execute_start_timer` gain a `salvaged: bool` parameter.
  `TimerSkill::dispatch`'s scoped LLM call reads `tool_call.salvaged`,
  records it on the `voice.intent` span, and threads it through.
  Regex-claimed dispatch always passes `salvaged = false`.
- `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`:
  `resolve_via_llm` and `dispatch_resolved` thread the same flag through
  for the aggregator-fallthrough path (the same salvage mechanism can fire
  there too), so `start_timer` reached via either route is covered.
  `resolve_via_llm` also records `state_change.salvaged` on its
  `voice.intent` span (`scope=aggregator`), matching the scoped path's span
  attr, so the nightly audit can join on the same attribute regardless of
  route.
- `crates/radiobox-orchestrator/tests/http_common/mod.rs`: new stub
  helpers — `spawn_ollama_returning_prose` (free-form-prose `/api/chat`
  reply, forces salvage on every call), `spawn_ollama_picker_and_prose_stub`
  (discriminates the skill-picker's `pick_skill` call from a scoped/
  aggregator `chat` call by whether the request body carries a `tools`
  field, answering each differently), and `spawn_piper_capturing_text`
  (captures the exact `text` sent to Piper's `/speak`, not just a call
  count).
- `crates/radiobox-orchestrator/tests/http_say_timer.rs`: two new `/say`
  end-to-end tests —
  `say_picker_routed_salvaged_start_timer_announces_undo_and_arms` (LLM
  picker enabled, routes into `TimerSkill::dispatch`'s scoped LLM call) and
  `say_aggregator_salvaged_start_timer_announces_undo_and_arms` (no picker,
  routes into the aggregator fallthrough) — proving the real
  `ollama.rs`→dispatch plumbing on BOTH routes, not a hand-passed
  `salvaged` literal.
- `openspec/specs/voice-timers/spec.md`: the "Voice command starts a
  timer" requirement's canned/Piper-confirmation sentence is extended
  (MODIFIED) to describe the salvaged-path announce+undo confirmation, with
  a new scenario.

## Capabilities

### Modified Capabilities

- `voice-timers`: extend the "Voice command starts a timer" requirement so
  a `start_timer` reached via low-trust (salvaged) extraction speaks an
  announce+undo confirmation instead of the normal canned/Piper ack, while
  still arming the timer.

## Impact

- **Code**: `crates/radiobox-voice/src/tools.rs`,
  `crates/radiobox-voice/src/ollama.rs`,
  `crates/radiobox-orchestrator/src/timer/ack.rs`,
  `crates/radiobox-orchestrator/src/skills/timer.rs`,
  `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`.
  **Tests**: `crates/radiobox-orchestrator/tests/http_common/mod.rs`,
  `crates/radiobox-orchestrator/tests/http_say_timer.rs`. No
  cross-service HTTP contract changes — `radiobox-voice` is a lib crate
  consumed in-process by the orchestrator.
- **Test churn**: existing literal `ToolCall { name, arguments }`
  constructions in `radiobox-orchestrator`'s test modules
  (`skills/spotify.rs`, `tests/level4_e2e.rs`) gained `..Default::default()`
  to pick up the new field; behaviour is unchanged (`salvaged` defaults to
  `false`).
- **Residual risk — picker-confidence trust signal**: this change does not
  touch the picker's confidence score itself (still uncalibrated on
  garbled ASR, per the issue). It only gates the ONE low-trust signal
  available today (`salvaged`). A future picker-confidence floor/calibration
  pass is out of scope here (flagged as item 3 in the issue's candidate
  list, not pursued).
- **Known accepted limitation — the undo hint can go stale under
  multi-timer**: "say cancel to undo" rides the existing `cancel_timer`
  voice command, which (per the `voice-timers` "Addressing 'the timer'
  with multiple timers running" requirement) targets the single running
  timer, or the **most recently set** one when several are running. If,
  between the announce+undo confirmation and the user saying "cancel",
  ANOTHER `start_timer` arms (salvaged or not), a bare "cancel" now
  repoints to that newer timer, not the one the announcement was about —
  the spoken undo hint is technically stale in that window. This is
  accepted rather than fixed here: it is the same selector ambiguity the
  multi-timer voice surface already has for every other bare timer
  command (not introduced by this change), the window is narrow (another
  `start_timer` has to land between the announcement and the "cancel"),
  and fixing it would mean either a label-aware undo ("say cancel timer
  three") — which needs the multi-timer intent surface issue 05 is
  scoped to, not this one — or holding a per-turn undo token, which
  reintroduces exactly the follow-up-capture dependency the announce+undo
  shape was chosen to avoid. Revisit if the nightly audit shows this
  colliding in practice.
- **No deploy/infra changes** — pure in-process Rust logic, ships on the
  next normal `make deploy-vm` / prod rollout.
