# Confirmation gate for state-changing intents from low-trust extraction paths

Status: DONE — deployed and verified deployed 2026-08-02 (reconciliation pass): 1639e27 is an ancestor of the Pi's
running orchestrator image (`radiobox-orchestrator:debian-bookworm-34a754f`).

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): implemented as
  OpenSpec change `openspec/changes/salvaged-state-change-announce-undo/`.
  `ToolCall` gains a `salvaged: bool` provenance flag set by the ollama.rs
  prose-salvage path; a salvaged `start_timer` still arms but always speaks
  "Started a timer for N minutes — say cancel to undo." (Piper, never
  canned) via both the scoped TimerSkill route and the aggregator
  fallthrough; structured extraction is byte-identical (10 pre-existing
  http_say_timer tests untouched). `state_change.salvaged` span attr on
  both routes' voice.intent spans + greppable audit log line for issue 06.
  Critic blockers fixed with two wiremock e2e tests through the real /say
  route (picker-routed and aggregator-routed prose salvage), each proven
  red when the flag is hardcoded false. `cancel_timer` spoken text
  unchanged by decision (cancelling already discloses the change); undo
  hint staleness under multi-timer recorded as accepted limitation.
  make test-local green ×3; VM test-all at end of loop. Residual (kept in
  Direction below, out of scope here): playback-verb sanity decline in the
  timer skill, picker-confidence calibration.

Triage 2026-07-24: UX decided — **announce + undo** ("Started a
25-minute timer — say cancel to undo"), not echo-confirm. No extra
turn, no dependency on follow-up capture (which VAD-bails today, issue
02). Applies when the winning tool-call came via prose-salvage or other
retry/fallback extraction; happy-path extraction stays as-is.

## Problem

On 2026-07-24 the box **armed a real 25-minute timer** from a seek request:

- F4 `4daae538` 17:58:04 — ASR: `forward wine, 25 minutes.` (user asking to
  skip forward in PM). Picker classifier: `timer` at **0.9997** confidence.
  Gemma prose-salvage: `start_timer(duration_secs=1500, heard_text='forward
  wine, 25 minutes.')`. Timer armed silently.
- The timer chimed at 18:23:12; the user's "Jarvis stop" was eaten by the
  VAD bail (F8 in the audit) — compound failure, box chimed on unwanted.
- F5 `9b6bf646` 17:58:17 — retry `ford wine, 20 minutes.` → timer intent
  `ok=false` → spoken error.

Two systemic facts: (a) the picker's confidence is uncalibrated on
off-distribution (garbled-ASR) text, so it cannot be used as a trust
signal; (b) `tool_call.salvaged_from_prose` (the nvfp4 salvage path, see
memory of the aggregator think:false work) is exactly the low-trust path
that should not be allowed to mutate state unannounced.

## Direction (decide shape at triage)

Programme design rule: unsure degrades to clarification, never to a
state-changing action. Candidate implementation, narrowest first:

1. **Echo-confirm on salvage**: when the winning tool-call came via
   prose-salvage (or any retry/fallback extraction), state-changing intents
   (start/cancel timer, alarms — enumerate the list) speak back "Starting a
   25-minute timer — OK?" and require a yes via the existing follow-up
   capture, instead of executing directly. Read-only intents stay as-is.
2. Optional second signal: transcript/heard_text sanity — if the utterance
   contains playback-verbs ("forward", "rewind", "skip") the timer skill
   should decline rather than extract a duration.
3. Longer-term (separate issue if pursued): calibrate or floor the picker —
   measure classifier confidence on the corpus's garbled transcripts and
   stop treating >0.99 as meaningful.

UX decided at triage (see Status note): announce + undo. It avoids the
extra turn and the VAD-bail risk a confirm round-trip would inherit.

## Acceptance

- Replaying F4's transcript can no longer silently arm a timer: it either
  asks, or announces with undo, per the decided shape.
- Legit timer requests ("set a timer for 10 minutes") still work in one
  turn on the happy path (regex/scoped extraction, not salvage) — no UX tax
  on clean input.
- Tests at the skill-router surface per the TDD convention.
