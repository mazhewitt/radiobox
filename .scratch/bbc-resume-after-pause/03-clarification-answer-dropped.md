# Bug: answer to "what would you like to play?" is dropped silently

Status: needs-triage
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
