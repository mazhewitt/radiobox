## Context

ROADMAP S6 (the maths and conversions skill) is an OPTIONAL slice that has gone from "may or may not happen" to "design-ready" after an empirical Gemma probe during exploration. Three findings drove the architecture:

1. **`gemma4:e4b-nvfp4` is fast and capable on this workload** — 8/10 representative maths utterances normalised correctly at 600–900 ms warm, GSM8K ~83%, LMArena ~1300 Elo. The model has the maths knowledge.
2. **But it has a stable refusal on bare "X percent of Y"** — 100% empty responses across temperature 0 and 0.4, `think:true` and `think:false`, with and without "NEVER refuse" in the prompt, with and without literal few-shot examples in the system prompt, with and without a leading clarifier verb. `"20% of 80"` works fine (5/5). `"fifteen percent tip on 47 pounds"` works fine. Only the bare construction fails. Not stochastic; reproducible.
3. **The maths input shape is *narrow*.** Kitchen maths is repetitive: percentages, fractions of, simple +-×÷, unit conversions between ~20 common kitchen units. The family vocabulary is small and bounded — exactly the shape a deterministic parser handles well and an LLM handles fine but expensively.

That combination — capable LLM, one stubborn quirk, narrow input — points away from the S5 weather pattern (LLM-routed end-to-end with template as failure fallback) and toward a **parser-first architecture with LLM as long-tail fallback**. This change captures that design choice and the reasoning, so the next person (probably me) doesn't have to rerun the probe to remember why.

Existing infrastructure carries most of the weight:

- The picker (TF-IDF + LR or LLM-pick) already classifies utterances at the routing layer — adding `maths` is a corpus update, not a new mechanism.
- [`WeatherSkill`](../../../crates/radiobox-orchestrator/src/skills/weather.rs) is the picker-routed scoped-LLM template — `claim=None`, `try_dispatch=None`, scoped `dispatch` with `tools=[weather_query]` only. MathsSkill mirrors this shape.
- [`TimerSkill`](../../../crates/radiobox-orchestrator/src/skills/timer.rs) is the precedent for deterministic word-phrase parsing inside a skill (`"an hour and a half"` → 5400 s). Maths needs the same parsing posture, slightly wider vocabulary.
- `dispatch_confirmation` is the variable-length-prose seam; MathsSkill speaks via that path with template prose.
- The activations buffer schema already accommodates new `intent.skill` / `intent.command` values via its forward-compatibility clause.

## Goals / Non-Goals

**Goals:**

- Answer the family's actual kitchen-maths and unit-conversion phrasings — percentages, fractions of, basic arithmetic, mass/volume/temperature conversions — with a short spoken sentence carrying the answer.
- **Bypass the `gemma4:e4b` "X percent of Y" refusal** without prompt-engineering or model-switching. The parser-first design *defines the bug away* for the patterns the family uses most.
- Minimise spoken-response latency on the common path: parser-hit turns are sub-100 ms before TTS, vs. ~700 ms for the LLM-route.
- Long-tail robustness via the existing Gemma fallback. When the parser doesn't recognise a phrasing, the model handles it at the same latency as any other scoped skill call.
- Always speak something. A maths question that returns silence is worse than a "didn't catch that" template.
- Keep the change additive — no behaviour changes to existing skills, no regressions to the picker.

**Non-Goals:**

- Symbolic maths (no algebra, no equations, no calculus). ROADMAP S6 *Does not ship*.
- Currency conversion — needs a live rates API and a daily cache. Out for v1.
- Square roots, exponents, trig, logarithms. Parser doesn't match them and the `calculate` schema is `+-*/` only; user hears the polite template.
- Recipe scaling with implicit ingredient context ("scale this recipe from 4 to 6 servings"). The maths skill has no recipe state to scale against — the bare scale-factor answer ("multiply everything by 1.5") falls out of the parser's `<num> to <num>` ratio shape for free; storing the ingredient list belongs to the future foreground-mode recipe skill (ROADMAP S8+).
- "Triple" and "double" as full text-rewriting verbs over arbitrary phrases. The parser accepts them only as multiplier verbs over a single `<num> [<unit>]` operand ("triple 1 and a half cups" → `calculate("3*1.5")`). Anything more elaborate falls to the Gemma fallback.
- Live Gemma prose composition of the answer. Deliberate deviation from S5 (see decision below).
- Multi-skill stacking ("set a timer for half of 30 minutes") — the picker routes to one skill; if maths runs, no timer is set.
- A second classifier inside the skill to pick `calculate` vs `convert`. The shape difference is regex-trivial (presence of two unit tokens ⇒ convert).

## Decisions

### Parser-first with Gemma fallback (Option B)

**Decision.** `MathsSkill::dispatch` runs a deterministic grammar parser before any LLM call. If the parser matches, the skill dispatches directly via the evalexpr/unit-table backends. If the parser does not match, the skill issues a scoped Gemma call with `tools=[calculate_schema, convert_schema]`. If Gemma returns a valid tool call, the skill dispatches as if the parser had produced it. If Gemma returns empty or invalid, the skill speaks a polite template.

**Rationale.**

- The empirical probe established two facts that the design has to honour: (a) Gemma is fast enough that we *could* route everything through it (~700 ms warm), and (b) Gemma has a reproducible refusal on a phrasing that matters ("X percent of Y" — exactly the percent calculation that's most common in kitchen contexts). Routing percent calculations through the parser sidesteps a real bug, not a hypothetical one.
- The parser is also faster than the LLM path on the patterns it handles — sub-100 ms vs. ~700 ms — which closes the latency gap with TimerSkill's deterministic parsing path. Family voice helpers feel snappier when the common case is fast even if the slow case is identical.
- Two paths are *more* observable than one — `intent.via = "regex"` on parser hits, `"llm"` on Gemma fallback. Telemetry shows the parser's real-world coverage and dictates whether to grow the grammar or live with the LLM path. Without this split, "parser bug" and "LLM quirk" are indistinguishable.
- Future-proof: if a later Gemma fixes the "percent" refusal, the parser still wins on latency. If we ever consider deleting the LLM call, the activation log already tells us whether the parser covers >95% of real utterances.

**Alternatives considered.**

- **Gemma-only (Option from the S5 mirror).** Rejected — would ship with a known refusal on a common phrasing. Could be patched with a `RADIOBOX_MATHS_PRE_REWRITER=1` regex hack, but adding a deterministic pre-rewriter to bypass an LLM quirk *is* Option B. We may as well do it cleanly.
- **Parser-only (no LLM at all).** Rejected — number-word parsing for the long tail ("two hundred and fifty-seven") is real work, and the LLM does it for free at acceptable latency. We don't need to commit to deleting the LLM until we've shipped and watched the activation log for a few weeks.
- **Promote the picker classifier inward (Option C from exploration).** Rejected — a second classifier picking `calculate` vs `convert` adds infrastructure for a decision a regex makes trivially (two unit tokens ⇒ convert). The picker classifier earns its keep at routing; the in-skill parser earns its keep at argument extraction. Different jobs.

### No Gemma prose hop on the response side

**Decision.** The spoken response is composed from a deterministic template — `"<verbal-expression> is <result>."` for calculate, `"<value> <from-unit> is <result> <to-unit>."` for convert. No `ollama::chat_text` round-trip to summarise the answer.

**Rationale.**

- Unlike weather (where the structured forecast has 30+ fields across 7 days and Gemma's job is real summarisation), maths has *one number* in the output. There's nothing to summarise. The template *is* the right shape.
- The LLM round-trip would add 600+ ms for zero accuracy benefit and a non-zero risk of the model *changing the number* in transit. The whole reason the maths backend is deterministic (evalexpr, unit table) is to prevent LLM-computed answers; piping the answer back through the LLM for "prose polish" undoes that guarantee.
- Spoken numbers via Piper handle "187.5" as "one hundred eighty-seven point five" — acceptable for a kitchen helper. Confirmed during implementation by ear-testing the template before merging.
- This is a deliberate deviation from the S5 INFO pattern documented in [`archive/2026-05-13-weather-skill/design.md`](../../changes/archive/2026-05-13-weather-skill/design.md). Weather's prose hop is justified by the data shape; maths's data shape doesn't justify it.

**Alternatives considered.**

- **Gemma prose pass for "natural" phrasing.** Rejected — the cost is a 600ms latency tax and a hallucination surface for the one thing we worked to make deterministic.
- **Two templates per command (one verbose, one terse) chosen randomly to feel natural.** Rejected — over-engineering for a kitchen helper. One clean template per command is plenty.

### Units via hand-rolled lookup tables, not the `uom` crate

**Decision.** A small Rust module (~80 LOC) holds:

- An alias HashMap (`"grams"` → `g`, `"fl oz"` → `fl_oz`, `"stick"` → mass alias for 113 g, …).
- A per-pair multiplicative factor table for mass, volume, distance.
- An affine `(value, from, to) → result` function for °C ↔ °F.
- A 9-entry stepped table for **gas mark ↔ °C** (gm1=140 … gm9=240), with bidirectional lookup and nearest-mark on the °C→gm side.
- A 4-entry semantic-oven map (slow=140 °C, moderate=180 °C, hot=220 °C, very hot=240 °C) used as `from_unit` only.
- A 12-entry ingredient-density map (flour, sugar, brown sugar, butter, oats, rice, honey, milk, water, cocoa, almonds, salt) keyed by canonical ingredient name. The `convert` tool gains an optional `ingredient` argument; volume↔mass requires it, else `unsupported_unit`.

**Rationale.**

- Voice transcripts produce "grams", "gram", "g", "grammes", "grahms" interchangeably. `uom` is parametric and strict — it expects symbol strings, not normalised aliases. Adding a normalisation layer on top of `uom` is exactly the lookup table without the dependency.
- The kitchen surface area is tiny — ~25 canonical units, ~12 density entries, 9 gas-mark levels. Enumeration beats abstraction at this scale.
- `cup` ambiguity (US 240 ml vs UK 284 ml vs metric 250 ml) wants a *policy* — the household is in Küsnacht, so metric. `uom` would force a choice anyway; the lookup table makes the policy visible in source.
- Gas mark and semantic oven temperatures (UK / European kitchen vocabulary, see family-phrasing review 2026-05-21) are *named discrete levels*, not multiplicative factors. They don't fit `uom`'s parametric model at all — they want a fixed lookup. Same module, same shape.
- Ingredient density is the same shape one layer up: pick the density by ingredient, then multiply. Without an ingredient name, "cup → grams" is genuinely ambiguous (flour ≠ butter); the table makes that explicit rather than guessing.
- Removing a dependency removes a maintenance surface. The orchestrator's `Cargo.toml` already pulls in enough; we don't need another crate for ~80 lines of arithmetic.

**Alternatives considered.**

- **`uom` crate.** Rejected — strict typing, awkward voice phrasings, and no fit for gas-mark/semantic-oven/ingredient-density which aren't true unit conversions.
- **`unit-conversion` / `units-rs` crate.** Rejected — same shape as uom plus less mature; the lookup table is the same size and we control it.
- **One `ingredient_volume_to_mass` tool separate from `convert`.** Rejected — doubles the picker/Gemma decision surface for what's the same user intent ("how heavy is X cups of Y"). Optional argument on the existing schema keeps the tool count at two.

### Picker routing, not regex claim

**Decision.** `MathsSkill::claim` returns `None`. The skill is picker-routed (classifier or LLM). The aggregator path includes the maths tools as an overlay safety net per [`feedback_picker_as_overlay_not_replacement`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_as_overlay_not_replacement.md).

**Rationale.**

- There's no closed-vocab regex for "maths" that's worth maintaining. The phrasings overlap with too many other skills ("set a timer for half an hour" vs "half of 360"); only routing-aware classification disambiguates.
- The picker already handles weather with `claim=None`. Same shape; same scoped-LLM discipline; same activation log story (`route_path = picker_routed` on the picker hit; `route_path = aggregator_fallthrough` on the safety-net hit).
- Including maths tools in the aggregator union (alongside the picker route) costs prompt bytes on every aggregator call but matches the team's stated rule. The bytes are tens, not hundreds — measured during implementation.

**Alternatives considered.**

- **Regex claim on `\b(percent|times|divided by|cups|grams|ounces)\b`.** Rejected — too greedy. "Twenty percent of milk in the pan is cream" is not a maths utterance; the picker handles intent shape better than keyword presence.
- **Aggregator-only (skip the picker, only safety-net).** Rejected — defeats the picker's purpose for the case where the percent failure happens. Picker routing keeps Gemma's scoped call sized correctly.

### `intent.via` tags both code paths

**Decision.** Successful parser dispatch sets `intent.via = "regex"`. Successful Gemma fallback dispatch sets `intent.via = "llm"`. The polite-template path (Gemma returned empty/invalid) sets `intent.via = "llm"` and a `state: "fallback_template"` flag on the result envelope.

**Rationale.**

- The activations buffer is the only signal that tells us whether the parser is earning its keep. Without this split, we can't answer "should we keep the LLM fallback?" in three months.
- `"regex"` is the existing tag for deterministic dispatch (see `TimerSkill`); no schema addition needed.
- The fallback-template flag distinguishes "Gemma quirked out" from "Gemma routed correctly" — different remediation paths if the failure rate grows.

## Risks / Trade-offs

[Parser shadowing real skills] → Not possible. `MathsSkill::claim` returns `None`; routing is the picker's job. The parser only runs *inside* `dispatch` after the picker has chosen `maths`. Misrouted utterances are bounded by the picker's existing precision.

[Number-word lexer gaps] → The lexer handles digit form, spelled-out integers up to 999, "a"/"an"/"one" = 1, and a fixed set of fractions (half, third, quarter, two thirds, three quarters). Anything outside that — "two thousand four hundred and seventeen" — drops to the Gemma fallback path, which handles it correctly (probe-verified at 622–905 ms warm).

[Spoken fractions and decimals] → "187.5" via Piper is "one hundred eighty-seven point five". Acceptable for a kitchen helper. Mitigation: round to one decimal place in the template; expose a follow-up if "and a half" turns out to be wanted.

[`cup` ambiguity] → Pinned to metric (250 ml) in the unit table and in `MATHS_PROMPT_FRAGMENT` so the Gemma fallback agrees with the parser. Risk that a recipe explicitly says "US cup" → out of scope for v1; the family doesn't use US recipes. Reconsider if a wrong answer ships.

[Aggregator prompt bloat] → Adding two maths tools and a prompt fragment to the aggregator union increases the system-prompt byte count on every aggregator-routed turn (BBC, Spotify, etc.). The increase is small (~400 bytes). Mitigation: measured during implementation; if it provably regresses a BBC routing benchmark, downgrade maths to scoped-only and document the deviation.

[Gemma fallback latency on parser-miss path] → Adds ~700 ms warm. Acceptable — same budget as every other scoped LLM skill. If the parser covers >90% of real traffic, this is rarely felt.

[Picker confusion between calculate-shape and convert-shape utterances] → Both shapes use the same `maths` skill id at the picker layer; the in-skill parser disambiguates. Picker doesn't need a sub-label.

[Parser-vs-LLM divergence on the same utterance] → Possible: the parser handles `"twenty percent of eighty"` as `(20/100)*80 = 16`; Gemma (when it doesn't refuse) might emit `0.20*80 = 16`. Both produce the same answer. No divergence risk for the supported parser shapes; off-grammar utterances by definition only hit the LLM path.

[ROADMAP says LLM-driven, "prompt is short" — design pivots to parser-first] → Acknowledged. The ROADMAP entry pre-dated the gemma4:e4b refusal probe. The pivot is empirically grounded; the architecture is still "small LLM prompt + tools" for the fallback path.

[Long-term: parser drift as Gemma improves] → If a later Gemma fixes the refusal *and* gains speed, the parser becomes pure latency optimisation rather than a workaround. Both paths still earn their keep; deletion is a future decision driven by activation telemetry.
