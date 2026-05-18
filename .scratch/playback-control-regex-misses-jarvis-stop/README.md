# playback_control regex-claim misses "Jarvis, stop." form

Status: needs-triage
Reported: 2026-05-18
Reporter: mazda (surfaced by `tighten-voice-turn-latency-budget` corpus replay — see `.scratch/tighten-voice-turn-latency-budget-spike/corpus_replay_nvfp4.json` row "Jarvis, stop." which appeared in the LLM corpus rather than being regex-claimed)

## What

The `playback_control` regex claim should catch bare-stop variants without
needing the LLM, but the corpus replay showed `"Jarvis, stop."` falling
through to the aggregator instead. Two plausible causes:

1. The wake-phrase strip regex (`RADIOBOX_WAKE_PHRASE_STRIP_REGEX`)
   doesn't strip a trailing comma after "jarvis" — so the post-strip text
   is `"stop."` with leading whitespace that fails an anchored regex.
2. Or `playback_control`'s `^stop\b` anchor doesn't tolerate the
   leading whitespace / punctuation produced by ASR.

While the pre-change build's aggregator could still route bare-stop
correctly, post-`tighten-voice-turn-latency-budget` the aggregator path
is the slow one (~4 s vs scoped ~1 s vs regex ~0 s). Every utterance
that falls to the aggregator when it could regex-claim costs ~4 seconds.

## Repro

1. POST `/say` with text `"Jarvis, stop."` (or speak it through the
   wakeword pipeline).
2. Check the orchestrator activation: `intent.via` should be `regex`,
   `intent.skill` should be `playback-control`. If it's `via=llm` and
   skill `playback-control` (or worse, some other skill), the regex
   claim missed.

## Fix sketch

- Audit the wake-strip regex on `Utterance.text` before regex-claim
  matching. Strip trailing punctuation+whitespace too.
- Loosen `PLAYBACK_PATTERNS` anchors to allow leading whitespace.
- Add the corpus's "Jarvis, stop." (and any siblings) as test cases on
  `PlaybackControlSkill::match_regex`.

## Impact

Each affected utterance costs ~3.2 s of aggregator latency vs an
expected 0 s regex-claim. Common bare-stop phrasings come up several
times per day; cumulative win is real.

## Out of scope here

Not in scope for `tighten-voice-turn-latency-budget`; the change
deliberately preserved regex-claim semantics. This is a separate
correctness/coverage gap. Track as its own change when promoting.
