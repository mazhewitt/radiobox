# A ladder of steps for understanding a turn: regex → picker → Kev → larger LLM → Gemini (web), with spoken cues

Status: ready-for-human (D1–D6 decided 2026-11-24, Maz — see "## Decided 2026-11-24"; step 1 is the OpenSpec change `kev-ranker`, step 2 is `01-pass-up-shape-and-ladder-spans.md`, the web step is on hold) — was: ready-for-human (2026-11-11 — needs Maz's design decisions, D1–D6 below, before it can be sliced)
Reported: 2026-11-11
Reporter: Maz (idea), Claude (write-up)

## What Maz wants

> Regex → Picker → Kev → larger LLM like Qwen 27B → Gemini for web, with appropriate
> "searching…" / "let me think about that" cues.

The order runs cheapest and fastest first. A turn moves up only when the current step is not
sure enough. When a turn reaches a slow step, the box first says a short holding line, so the
household knows it heard them.

## What exists today (facts checked 2026-11-11)

Routing already uses a cascade with this shape (`design/DESIGN.md` §Skills,
`openspec/specs/skill-routing/spec.md`):

1. **Regex claim.** Each skill's `claim` is a deterministic regex. About 80 % of real usage
   stops here, with no LLM call.
2. **Picker** (`RADIOBOX_SKILL_PICKER_KIND=hybrid`). A TF-IDF + logistic-regression classifier
   (`picker_weights.json`, under 1 ms) runs first. When its confidence is below
   `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` (0.7), a Gemma picker call follows
   (`radiobox-voice/src/ollama.rs` `pick_skill`).
3. **Scoped LLM.** A Gemma call with one skill's prompt fragment and tool subset.
4. **Aggregator fallthrough.** A Gemma call with the union of every skill's prompt and tools.
   This is the safety net.

Inside the BBC skill, a second set of decisions is also made by Gemma calls: the decider and
the on-demand ranker (`crates/radiobox-orchestrator/src/ranking.rs`, `RankDecision`).

Kev results (`.scratch/kev-decision-model/01`, measured on the Studio 2026-11-11):

| Call | Kev result | Verdict |
|---|---|---|
| Ranker | Wrong plays 2/88 vs Gemma's 26/88; p95 52 ms | **GO** |
| Picker LLM leg | Tie on accuracy | Kev-chosen answers with p ≥ 0.7 were right 95 % of the time and covered 70 % of cases |
| Decider | Wash | Leave on Gemma |

Kev can only **choose among options it is given**. It cannot extract slots ("10 minutes",
"Desert Island Discs"), call tools, or write a reply.

`.scratch/gemini-web-query-skill` is refined (unit 1 = an OpenSpec proposal). The prod ASR is
forced to English (`.scratch/asr-german-questions/01`), so German questions do not reach any
step yet.

## The design questions (Maz to decide)

### D1. Two ladders, not one

Choosing *which* skill and doing the skill's work are different jobs:

- **Routing ladder:** regex → classifier → Kev → LLM picker. Kev fits here as a replacement for
  the Gemma leg of the hybrid picker, or as an extra step before it.
- **Work ladder:** fill in the details, call the tool, write the reply. Only a generative model
  can do this. Kev can help only where the work is itself a choice, such as the ranker.

**Recommendation:** treat these as two ladders that share the same "pass it up" rule. Don't
build one long chain.

### D2. Every step must be able to say "not sure, pass it up"

| Step | Its signal | Exists? |
|---|---|---|
| Regex | Match or no match | Yes |
| Classifier picker | Probability of the top skill vs 0.7 | Yes |
| Kev | p(top), split into play / ask / pass-up bands | Measured, not yet wired in |
| Larger local LLM | No reliable self-confidence | — it is the last local step |

**Recommendation:** each step returns `Decided(x)` or `PassUp(reason)`, and every pass-up is
counted in a span attribute (`ladder.step`, `ladder.pass_up_reason`). We can then see where
turns end up before tuning any thresholds.

### D3. The larger local LLM: replace Gemma, or add above it?

- **Memory:** fits. The Studio has 96 GB. Gemma uses about 22 GB with its context, Kev
  9.3 GB, plus large-v3 ASR. A 27B model at 4-bit uses about 17 GB plus its context.
- **Speed:** a dense 27B model generates tokens several times slower than Gemma e4b. The
  aggregator's prompt is about 9.7k tokens, and reading it in cold already broke a deadline
  once (memory: aggregator cold prefill). A 27B model would make that worse.
- **Which model:** "Qwen 3.8 27B" is not confirmed to exist. Choose whichever 27B-class models
  are current when this is measured.

**Options:**

- **A. Above Gemma.** The 27B model only gets turns that Gemma/Kev pass up. Gemma stays the
  fast generator.
- **B. Replace Gemma.** One generative model is resident; every scoped call is slower.
- **C. Measure first.** Run a Studio bake-off like the Kev one: the same corpora and the same
  `studio_probe.py`-style latency probe, with and without the 27B model loaded.

**Recommendation:** C, then probably A. Gemma's weakness on the ranker was refusing to answer
"none of these", which Kev fixes. It wasn't a lack of general ability. So the case for a
bigger model needs its own evidence: turns that Gemma gets wrong and a 27B model gets right,
taken from the turn audit.

### D4. Gemini is a destination, not the last step

If Gemini sits at the top of the ladder, every misheard mumble that nothing local can parse
would be sent to Google. That includes invented transcripts such as the one in
`bbc-resume-after-pause/04`, which turned 1.3 s of noise into a 15-word command. And a real
web question ("When does the Migros close?") would wait for every local step to give up
first.

**Recommendation:** `web_query` is a **skill that routing picks**, through a regex for
"what/when/who … today" shapes plus the classifier and Kev, as
`.scratch/gemini-web-query-skill` already plans. The ladder never falls through to the cloud.
When nothing local is sure, the box asks the user to say it again; it does not ask Google.

### D5. Spoken cues

- **When:** only when the chosen step is *expected* to take longer than about 1.5 s, i.e. the
  27B model or Gemini. Never on every step up; the fast steps finish before a cue would end.
- **Wording:**
  - local thinking: "Let me think about that…";
  - web: "Searching the web…". The web cue also tells the household that the question is
    leaving the house.
- **Delivery:** pre-rendered clips on the satellite, like the boop, so the cue does not wait
  for Piper. This keeps it independent of the TTS bake-off (`timer-improvements/02`).
- **Invariant:** once a cue has played, the turn must end with an answer or a spoken failure.
  This is the same rule as `deferred-ack-then-silence/01` (an ack that has played means a
  no-route must speak). It reuses that mechanism (`/cancel-ack` → `already_fired`), so cues
  and acks are one feature and can't play over each other.

**Decide:** the threshold (1.5 s?), the wording, and whether cues replace the current
"will do" ack on the slow path or come after it.

### D6. Order of work

**Recommendation:**

1. **Kev ranker integration.** This is the next refinement already queued in
   `kev-decision-model/01`, and it is the work-ladder step that is already measured.
2. **The `PassUp` shape and ladder spans (D2)** on the routing side, with no behaviour change.
   This shows how many turns each step would pass up.
3. **Kev on the picker's LLM leg**, using the p ≥ 0.7 band, once the spans from step 2 show
   the volume.
4. **The `web_query` skill and its "Searching the web…" cue** (gemini-web-query-skill, D4 + D5).
5. **The 27B bake-off (D3).** Add the 27B step only if the turn audit shows turns that need it.

## Decided 2026-11-24 (Maz)

- **D1: two ladders**, a routing ladder and a work ladder, sharing one "pass it up"
  rule. Not one long chain.
- **D2: the pass-up shape and the ladder spans are built before any threshold moves.**
  Each step returns `Decided(x)` or `PassUp(reason)`; every pass-up is recorded
  (`ladder.step`, `ladder.pass_up_reason`). No behaviour change. Item:
  `01-pass-up-shape-and-ladder-spans.md`.
- **D3: no 27B bake-off yet.** Gemma's ranker weakness was refusing to say "none of
  these", which Kev fixes. The bake-off is un-parked by evidence: ten audited turns in
  one month where Gemma had a correct transcript and the right skill and still got it
  wrong (the number is Claude's guess, accepted). If a bigger model is ever added it
  sits above Gemma (option A) and does not replace it.
- **D4: the cloud is a destination, not the last step.** `web_query` is a skill that
  routing picks. The ladder never falls through to it; when nothing local is sure, the
  box asks the user to say it again.
- **The web search is on hold** (Maz, 2026-11-24, after the session): "if the kev thing
  works then we might be able to do the websearch in the local llm". So the web step
  does not wait for API keys; it waits for the Kev ranker result, and may come back as
  a local-model skill. Note (claude): Kev only chooses among options it is given, so a
  local web answer means the generative model with a search tool. That reopens D3 when
  the web step is picked up again.
- **D5: cues.** A cue only when a step is expected to take more than 1.5 s;
  "Searching the web…" as a pre-rendered clip on the satellite; it replaces the
  "will do" ack on that path and does not follow it. "Let me think about that…" is not
  built until a slow local step exists. The cue ships with the web step, so it is on
  hold with it.
- **D6: order.**
  1. Kev ranker: OpenSpec change `kev-ranker`, now.
  2. Pass-up shape and ladder spans, once the Kev ranker has landed.
  3. Kev on the picker's LLM leg: decided from the span data of step 2.
  4. Web step: on hold (above).
  5. 27B bake-off: parked behind the D3 evidence bar.

## Related

- `.scratch/kev-decision-model/01-kev-for-classification-calls.md`: measured, GO for the
  ranker.
- `.scratch/gemini-web-query-skill/README.md`: refined, the web destination.
- `.scratch/deferred-ack-then-silence/01-will-do-ack-then-silent-weak-wake-no-route.md`: the
  cue/ack invariant.
- `.scratch/bbc-resume-after-pause/04-hallucinated-transcript-started-spotify.md`: why
  unparsed turns must not go to the cloud.
- `.scratch/asr-german-questions/01-asr-forced-english.md`: German web questions are blocked
  until this is settled.
- `.scratch/timer-improvements/02-better-tts-readiness.md`: the TTS engine. Cues avoid
  depending on it.
