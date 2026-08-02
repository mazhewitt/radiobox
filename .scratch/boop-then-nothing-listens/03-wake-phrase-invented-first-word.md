# Whisper invents the "hey", the strip misses, and the wake-only turn is routed as a command

Status: code deployed, verified deployed 2026-08-02 (reconciliation pass). CORRECTION: this did not land on 2026-07-31 as
a separate commit and there is no Comments section — `strip_wake_only_utterance`
landed inside 7d9f5ca (2026-07-29) and is present in the Pi's running
orchestrator image (`…-34a754f`). The deploy step is DONE; what remains is only
the week of `wake.strip_wake_only_utterance` counts.
Priority: medium
Reported: 2026-07-31
Reporter: mazda (dev VM — "I don't have any boop now on the vm")

## Symptom

User says "Hey Jarvis" and gets no boop and no window — instead the box
answers with LLM prose. Indistinguishable to the user from
[01](01-stripped-empty-boop-arms-no-window.md)'s original symptom, but a
completely different cause: the turn never reaches the short-circuit at all.

## Evidence (dev VM, 2026-07-31 13:05–13:06 UTC)

Four consecutive turns, each a plain "Hey Jarvis" with nothing following:

```
raw_transcript=i'm dave jarvis.   stripped=false → llm_fallthrough
raw_transcript=happy jarvis.      stripped=false → llm_fallthrough
raw_transcript=i'm tony jarvis.   stripped=false → llm_fallthrough
raw_transcript=stay jarvis.       stripped=false → llm_fallthrough
```

The satellite side was correct throughout (`wake.tick_held speech_ms=32
min_speech_ms=200`, dispatch 200 OK). It is the orchestrator's wake-phrase
strip that misses, so the transcript is not wake-phrase-only, so there is no
`wake.stripped_empty`, so no boop and no re-prompt.

### Not a VM artefact, and not a small-model artefact

Both worth stating because both were assumed at first and both were wrong:

- **Same ASR as prod.** `model_id=whisper.cpp/ggml-medium.en` on the VM's
  laptop ASR — byte-identical model id to `mac_studios.yml`.
- **Prod has it too.** 7 days of Pi orchestrator logs, wakeword turns that
  did NOT strip: **56 total, 4 of them ≤3 words ending in a j-word** —
  2× "happy jarvis.", 1× "stay jarvis.", 1× "thank you, jarvis." The
  XVF3800's AEC does not prevent it.

An earlier read of this data was wrong in an instructive way: "all 6
`wake.stripped_empty` turns transcribed cleanly as 'hey, jarvis.'" is
selection bias — a turn where Whisper invented a first word *cannot* appear
in a `stripped_empty` query, because it never stripped. The population to
query is the turns that did NOT strip.

## Root cause

Both existing strip passes work **forwards**: they must recognise what came
BEFORE the j-word (`crates/radiobox-orchestrator/src/wake_phrase.rs` — the
`FUZZY_WAKE_PREFIXES` table and the `hey|hi|ok|okay|ay|may|my` regex
alternation). Given the ~700 ms of audio a wake-phrase-only capture
contains, with no surrounding context, Whisper invents that leading word
freely. The inventions are unbounded; enumerating them is whack-a-mole (the
table is already 8 entries deep and still missed all four).

What is stable is the **shape**: a short utterance ending in a j-word with
nothing after it.

## Fix (implemented)

A third pass, tried only when both existing passes miss: **≤3 words, last
word starts with `j`, nothing but punctuation after it → `StrippedEmpty`.**

Bounded three ways:

1. **The wake-source gate.** Only `source=wakeword`, where the detector
   demonstrably fired and the preroll guarantees the audio opened with the
   wake phrase — so a trailing j-word in that window IS the wake phrase.
2. **The word budget** (3).
3. **The end-of-utterance guard** — nothing may follow the j-word. This is
   the guard `wake_phrase.rs` itself proposed when it rejected a
   `["play","jarvis"]` table entry for eating "play jarvis cocker"; that
   command is unaffected here.

Residual edge: a bare two-word request ending in the name ("play jarvis")
becomes a boop. Seven days of prod contained no such request, and — the
reason this is worth taking — [01](01-stripped-empty-boop-arms-no-window.md)
means the boop now opens a real window, so a mis-fire degrades to "ask
again" rather than a dropped turn. The same cost-asymmetry argument as the
tick suppression in 01's Comments: put the ambiguous judgement where being
wrong is recoverable.

## Files

- `crates/radiobox-orchestrator/src/wake_phrase.rs` (`strip_wake_only_utterance`,
  `WAKE_ONLY_MAX_WORDS`, ordering in `strip_wakeword`)
- `openspec/specs/speech-understanding/spec.md` (the strip requirement is now
  three passes, plus two scenarios)
- Siblings: [01](01-stripped-empty-boop-arms-no-window.md),
  [02](02-after-boop-window-too-short.md)
- Same class, earlier instance: `.scratch/wake-strip-now-this-is-jarvis-mishearing/`
- Lineage: `.scratch/voice-reliability/03-fuzzy-wake-prefix-strip.md` (the
  forward-looking table this pass backstops)

## Repro / replay

LogQL for the population — note it must query the turns that did NOT strip,
not the ones that did:

```
{unit="radiobox-orchestrator.service"} |= "post-ASR transcript ready" |= "stripped=false"
```

then filter to `raw_transcript` values of ≤3 words ending in a j-word.

## Watch after deploy

`wake.strip_wake_only_utterance` at INFO carries the transcript each time the
pass fires. Two things to watch for a week:

- the count should be small (~4/week in the prod sample) — a jump means the
  wake detector is firing on something else entirely
- every logged transcript should be recognisable as a mangled wake phrase; a
  real request in that list means the word budget or the guard needs
  tightening
