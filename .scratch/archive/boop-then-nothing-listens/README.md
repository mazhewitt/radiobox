# The boop promises "go ahead" and nothing is listening

Reported 2026-07-29 by mazda from prod: *"When you activate with 'Hey Jarvis
….' you get the tick and the boop and it doesn't listen. Giving a command in
one breath works."*

One user-visible symptom, **two independent root causes**. Which one fires on
a given "Hey Jarvis" + pause is decided by an acoustic coin-flip (whether the
wake word's trailing decay crosses the preroll/capture boundary), which is why
the box feels inconsistent rather than broken:

- **[01](01-stripped-empty-boop-arms-no-window.md)** — window 1 dispatches the
  bare wake phrase, the orchestrator's `stripped_empty` short-circuit plays a
  boop and **ends the turn with no capture window at all**. This is the one
  with the tick before the boop. 6 occurrences in 7 days.
  **Code done 2026-07-29** — the short-circuit now re-prompts into the
  satellite's own after-boop window; needs a Pi deploy + a spoken check.
- **[02](02-after-boop-window-too-short.md)** — window 1 bails cleanly, the
  satellite's late-boop second window *does* open, but its 3 s patience is too
  tight for a human reacting to the cue. 20 of 46 second windows time out at
  the ceiling. **Still open**, and now the more valuable of the two: with 01
  fixed, both paths land in that same window, so its patience governs every
  "Hey Jarvis" + pause.

- **[03](03-wake-phrase-invented-first-word.md)** — found while testing 01 on
  the dev VM 2026-07-31. A third way to get the same symptom, upstream of
  both: Whisper invents the leading word ("happy jarvis", "stay jarvis"), the
  wake-phrase strip misses, and the turn is routed to the LLM as a command —
  so there is no boop at all. 4 occurrences in 7 days of prod; **code done**.

They are separable and fixable independently; 01 is the one that matches the
reported symptom exactly, 02 is the more frequent, 03 is the one that stops
the other two from being reached.

Lineage: both trace back to `.scratch/voice-reliability/02-vad-short-command-endpointing.md`
(01 is its disclosed trade-off, now observed in the wild; 02 is the residual it
did not address).
