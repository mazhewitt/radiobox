## Why

Prod 2026-11-11 (`.scratch/bbc-resume-after-pause/03`): "Hey Jarvis, play." → "What would you
like to play?" → "From Our Own Correspondent." was silently dropped. The picker routed the reply
to bbc, bbc's scoped extraction found no tool in a verb-less name, and the open-mic guardrail
discarded it. The reply was the answer to the question the box had just asked.

## What Changes

- **Rule 1:** on an OPEN prompt, a reply the picker routes back to the skill that asked, which
  that skill cannot use as a bare command, re-enters the skill framed as its request (bbc:
  "play <reply>"). A full command for another skill still goes to that skill. Pre-checks
  (stop / dismissal / courtesy) are unchanged. Closed prompts get no re-entry.
- **Rule 2:** a reply the box acted on (answered, or confidently routed) that then fails speaks
  "Sorry, I couldn't find that." (unless the skill already voiced its own failure) and closes the
  window. A reply the picker cannot place stays a silent discard with the window held.
- Deterministic: no new decider token.
- Spotify's open "what would you like to play on Spotify?" prompt is not framed (only bbc).

## Impact

Orchestrator only (`follow_up.rs`, `http/listen/follow_up.rs`). No HTTP or resolver contract change.
