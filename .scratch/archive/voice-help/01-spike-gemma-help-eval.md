# Spike: Gemma trust eval for help answers (classification + grounded compose)

Status: done — eval run 2026-07-22 (see ../RESULTS.md): G1 pass-with-caveats (zero turn-stealing, 95% tool+topic, 85% strict subtopic), G3 pass-with-caveats (10/10 closed-loop fidelity, p95 339 ms). Human signed off 2026-07-26; 02 promoted to `openspec/changes/voice-help/`.
Reported: 2026-07-22
Reporter: mazda (from the voice-help explore session)

This spike answers the series' central question empirically: **which parts of
a help capability can prod-config Gemma (nvfp4, think:false) be trusted
with?** It is the gate for issues 02 and 03. No production code changes.

## What to build

An offline eval script (scratch-level, e.g. `.scratch/voice-help/eval/`, not
shipped) that runs against the laptop Ollama pinned to the prod-matching
version (0.30.8 — see memory: KV-cache session nondeterminism; use
`keep_alive: 0` between cases to avoid session-state flakiness), model =
the prod gemma nvfp4 tag.

### Inputs

1. **A real timer help doc** — author it against the just-landed multi-timer
   surface (`.scratch/timer-improvements/05-multi-timer-intent-surface.md`,
   commits 20a41fe / f5740d2; phrasings must be ones `TIMER_PROMPT_FRAGMENT`
   + the regex fast path actually accept). Subtopics: `basics`, `multiple`,
   `manage` (extend/pause/cancel/query).
2. **~20 realistic questions**, half covered by subtopics ("how do I set
   multiple timers?", "can I name a timer?"), half long-tail /
   cross-cutting ("can I set a timer while music is playing?", "what
   happens if two timers finish together?"). Plus ~5 **negative controls**
   that are commands, not questions ("set a pasta timer for ten minutes",
   "can you play radio 4?") — these must NOT classify as help.

### Two modes to measure

**Mode A — classification (for 02).** Prompt Gemma with a help-tool schema
(`help(topic, subtopic)`) alongside a realistic subset of the existing tool
union, in the style of `default_intent_prompt()`
(`crates/radiobox-common/src/skill_prompts.rs:1028`). Measure:
- topic/subtopic accuracy on the covered questions
- **turn-stealing rate** on the negative controls (a "can you play X?"
  routed to help is a hard fail)

**Mode B — grounded compose (for 03).** Second-call pattern: system prompt =
"answer using ONLY phrasings that appear in this doc" + the timer help doc;
user = the question. Measure per answer:
- **Closed-loop fidelity**: extract every quoted/taught phrasing from the
  answer and feed it back through the intent extractor
  (`radiobox_voice::intent`, `crates/radiobox-voice/src/lib.rs:40`). Every
  taught phrase must parse to the expected tool. This is mechanical — no
  human judgment needed.
- Relevance: did it answer the question asked (quick human skim).
- Latency p50/p95 for the second call (budget: must fit alongside the
  extraction call inside the ~8–10s turn deadline; note think:true is
  banned — it blew the deadline for the ranker).
- Fence/format junk (memory: nvfp4 ```json-fencing on free-form calls).

## Gate criteria (reviewed by human)

- **G1 (unlocks 02)**: Mode A ≥ ~90% topic/subtopic accuracy AND zero
  turn-stealing on negative controls.
- **G3 (unlocks 03)**: Mode B closed-loop fidelity ~100% (a single invented
  phrasing that fails re-parse is disqualifying — teaching a phrase that
  then fails destroys user trust in help permanently), p95 latency within
  budget.

## Output

A short `RESULTS.md` in this directory: per-mode numbers, failure examples
verbatim, and a recommendation line per gate (pass / pass-with-caveats /
fail). Update Status: lines on 02 and 03 accordingly.
