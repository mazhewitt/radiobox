# Confirmation gate for state-changing intents from low-trust extraction paths

Status: ready-for-agent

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
