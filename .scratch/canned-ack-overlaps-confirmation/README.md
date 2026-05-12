# Satellite "aye alright" overlaps with orchestrator confirmation on fast paths

Status: needs-triage

## Symptom

For fast-path commands (regex skill, e.g. "hey jarvis play radio 1"),
the satellite-local "aye alright" canned ack overlaps audibly with
the orchestrator's post-action confirmation ("playing radio 1"). Both
play through the same `plug:dmix` sink ~simultaneously, garbling the
user's confirmation.

Live UTM evidence, 2026-05-12: user reported "when you ask for radio 1
it's so fast that 'aye alright' overlaps with 'playing radio 1'".

## Why this happens

The satellite-local `play_canned_ack()` fires as soon as VAD endpoints
the captured utterance (immediate "we heard you" feedback) — see
`satellite/src/wakeword.py:run_loop`. The orchestrator's post-action
canned confirmation fires when the resolver returns. On the regex
fast path, the total roundtrip can be ~200ms (no LLM call), which is
shorter than the "aye alright" WAV's ~700-900ms duration. Result:
overlap.

This was the gap the satellite-local ack was designed to fill for the
slow gemma audio path (5-10s wall-clock). With the canned-confirm
short-circuit (memory `project_followup_canned_confirm_shortcircuit`)
collapsing that gap for many commands, the ack now overruns its
welcome.

## Options

A. **Time-gate the orchestrator's confirmation** on a minimum 700ms
   from `/listen` request receipt. Adds latency back to the fast
   path — undoes part of the canned-confirm win. Trade-off rejected
   inline.

B. **Drop the satellite-local ack** entirely. Rely on the
   orchestrator's confirmation as the sole post-action feedback.
   Slow gemma paths (5-10s) get awkward silence between command end
   and confirmation; arguably acceptable, but a regression for the
   audio-LLM path measured in `project_followup_asr_pivot`.

C. **Suppress satellite-local ack when ASR-fast-path is likely**.
   The satellite doesn't know in advance, but a hint header from the
   orchestrator on `/listen` response could backfeed: "this was
   regex-fast, skip the ack next time" — speculative and stateful.

D. **Stop the satellite-local ack when the orchestrator's
   confirmation arrives**. The orchestrator's `/play-canned/<id>`
   POST could implicitly cancel any in-flight satellite-local ack
   playback. Achievable: add a `stop_canned_ack()` call into the
   `/play-canned/<id>` handler that aborts the current sounddevice
   / aplay process before starting the new one. Closest to the
   user's mental model ("the confirmation supersedes the ack").

E. **Replace "aye alright" with a tone** (~150ms beep) instead of a
   voice phrase. Overlap is then audible but brief — feels like a
   tap-and-confirm, not a babble.

Recommended order: **D** first (minimal-scope, fixes the actual
overlap behaviour), then **E** as a polish if the tap-style cue is
preferred.

## Next steps

1. Implement option D: in `radiobox-wakeword`'s `do_POST` for
   `/play-canned/<phrase_id>`, kill any in-flight canned-ack
   playback (sounddevice + aplay subprocess) before starting the
   new phrase. The threading model already keeps the canned-ack
   thread loose — adding a stop primitive is straightforward.
2. Verify on UTM: "hey jarvis play radio 1" should produce a brief
   "aye al—" then "playing radio 1" (truncation acceptable) instead
   of overlap.
3. If truncation feels worse than overlap, escalate to option E
   (commission a `tap.wav` cue).

## Related

- `openspec/changes/unified-barge-in/` (this change's scope)
- `project_followup_canned_confirm_shortcircuit` memory (the win
  that made the gap small enough to expose this overlap)
