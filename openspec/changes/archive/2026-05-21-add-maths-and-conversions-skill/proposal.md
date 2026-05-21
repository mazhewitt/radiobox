## Why

Roadmap slice **S6 — Maths and conversions skill** (see [design/ROADMAP.md](../../../design/ROADMAP.md#L305)). The kitchen Pi gets quick mental-arithmetic and unit-conversion questions ("three quarters of 250 grams", "how many cups in 500ml", "20 percent of 80") all the time; today they fall through to the BBC LLM aggregator and either misfire or refuse. S6 closes that gap.

The design also resolves an empirical finding from a `gemma4:e4b-nvfp4` probe run during exploration: the model handles **8/10 representative maths utterances** correctly at 600–900 ms warm, but has a **stable, reproducible refusal on the bare "X percent of Y" construction** (returns empty content + no tool call, regardless of `think` mode, temperature, or in-prompt few-shot examples). `"X% of Y"` works fine; `"fifteen percent tip on 47 pounds"` works fine; only the bare spoken construction trips it. The architecture below routes around this by running a deterministic parser first and using Gemma only as the long-tail fallback.

This is phase 3 work (the on-VM orchestrator stack), single household (Küsnacht Pi mirrored by UTM laptop dev VM).

## What Changes

- **NEW** `MathsSkill` at `crates/radiobox-orchestrator/src/skills/maths.rs`. Picker-routed (mirrors [WeatherSkill](../../../crates/radiobox-orchestrator/src/skills/weather.rs)): `claim` returns `None`, `try_dispatch` returns `None`, scoped `dispatch` does the work. No regex claim path — the picker classifier/LLM routes "maths"-shaped utterances here.
- **NEW** deterministic grammar parser inside the skill (~120 LOC) that handles the common shapes the family actually says:
  - `<num> percent of <num>` → `calculate("(X/100)*Y")` ← routes around the Gemma refusal
  - `<num>% of <num>` → `calculate("(X/100)*Y")`
  - `<frac> of <num>` (half/third/quarter/three quarters/…) → `calculate("(X)*Y")`
  - `<num> <op> <num>` (plus/minus/times/divided by) → `calculate("X op Y")`
  - `(triple|double|halve) <num> [<unit>]` → `calculate("3*X" | "2*X" | "X/2")` (multiplier verbs)
  - `<num> <unit> in/to <unit>` → `convert(value, from_unit, to_unit)`
  - `how many <unit> in (a|one|<num>) <unit>` → `convert(value, from_unit, to_unit)`
  - `<num> <unit> of <ingredient> in <mass-unit>` and `(cup|tbsp|tsp) of <ingredient> in <mass-unit>` → `convert(…, ingredient="<ingredient>")` (ingredient-density volume↔mass)
  - `(a|one|<num>) stick(s) (of butter)? in <mass-unit>` → `convert` via the stick alias (1 stick = 113 g)
  - `(slow|moderate|hot|very hot) oven in (celsius|fahrenheit)` → `convert(…, from_unit="<named-oven>", to_unit=…)`
  - `<num> (F|fahrenheit|C|celsius) to gas mark` and `gas mark <num> in (celsius|fahrenheit)` → `convert(…)` against the gas-mark table
  - Number-word lexer covers digit form, spelled-out integers up to "nine hundred and ninety-nine", "a"/"an"/"one" = 1, common fractions, and mixed-number forms ("1 and a half" → 1.5).
- **NEW** scoped Gemma fallback. When the parser doesn't match, run `ollama::chat` with `MATHS_SCOPED_SYSTEM_PROMPT` and `tools=[calculate_schema, convert_schema]`. If Gemma returns a valid tool call → dispatch as if the parser produced it. If Gemma returns empty/invalid → speak a polite template (`"I can do arithmetic and conversions, but I didn't catch that one."`).
- **NEW** arithmetic backend: `evalexpr` crate evaluates the `calculate` expression. Pure deterministic; no `eval()`, no LLM-computed answers, no hallucination risk.
- **NEW** unit-conversion backend: hand-rolled lookup table (~80 LOC total) of ~25 unit aliases → canonical unit ids + a small factor table covering:
  - **Mass**: g, kg, mg, oz, lb (multiplicative).
  - **Volume**: ml, l, cup, tbsp, tsp, fl_oz (multiplicative; `cup` defaults to **metric 250 ml** given the Küsnacht context).
  - **Temperature**: °C, °F (affine).
  - **Distance**: cm, m, mm, km, in, ft (multiplicative).
  - **Stick**: 1 stick = 113 g (mass alias; the family only ever uses it for butter).
  - **Gas mark** ↔ °C/°F via a fixed 9-entry stepped table (gm1 = 140 °C, gm2 = 150 °C, gm3 = 165 °C, gm4 = 180 °C, gm5 = 190 °C, gm6 = 200 °C, gm7 = 220 °C, gm8 = 230 °C, gm9 = 240 °C). Bidirectional; nearest-mark on the °C→gm direction.
  - **Semantic oven temperatures**: slow = 140 °C, moderate = 180 °C, hot = 220 °C, very hot = 240 °C. Used as a `from_unit` only (the answer side is always °C or °F).
  - **Ingredient density**: optional `ingredient` field on `convert` lets cup/tbsp/tsp/ml ↔ g/oz/lb cross volume↔mass for ~12 common baking ingredients (flour 125 g/cup, sugar 200 g/cup, brown sugar 220 g/cup, butter 227 g/cup, oats 90 g/cup, rice 185 g/cup, honey 340 g/cup, milk 240 g/cup, water 240 g/cup, cocoa 100 g/cup, almonds 145 g/cup, salt 290 g/cup). Without an `ingredient`, volume↔mass returns `unsupported_unit`.
  - No `uom` crate — too strict for voice phrasings ("grams" vs "gram" vs "g" vs "grammes"), and the surface is small enough to enumerate.
- **NEW** prompt fragment + tool schemas in `crates/radiobox-common/src/skill_prompts.rs`: `MATHS_PROMPT_FRAGMENT`, `maths_tools()` returning `[calculate_schema(), convert_schema()]`.
- **NEW** wire-format additions: `Command::Calculate { expression, heard_text }` + `Command::Convert { value, from_unit, to_unit, ingredient, heard_text }` (where `ingredient` is `Option<String>`); matching `ResolvedPlayable::Calculate { … }` + `ResolvedPlayable::Convert { … }`. Resolver passes them through verbatim. Tool-call → command parsing in `crates/radiobox-voice/src/tools.rs`.
- **NEW** template prose helper: `"<verbal-expression> is <result>."` for calculate, `"<value> <from-unit> is <result> <to-unit>."` for convert. **No Gemma prose hop** — deliberately deviates from the S5 weather pattern. The answer is a single number; an LLM round-trip adds 600+ ms for zero accuracy gain and a non-zero hallucination risk.
- **MODIFIED** `crates/radiobox-orchestrator/src/skills/mod.rs`: register `MathsSkill::new()` in `build_llm_aggregate()` after `SpotifySkill`, so the aggregator union includes the maths tools as an overlay safety net (per `feedback_picker_as_overlay_not_replacement` — picker-routed skills stay in the aggregator for ASR-degraded and picker-failure paths).
- **MODIFIED** `crates/radiobox-orchestrator/src/voice_bridge.rs` (or wherever the `ResolvedPlayable → dispatch` demux lives — exact module identified at implementation time): new arms for `Calculate` and `Convert` calling `maths::dispatch_maths`.
- **MODIFIED** picker corpus (`picker_aug.csv` and the matrix harness): ~12–15 family-vocabulary maths phrasings labelled `maths`. Per `feedback_picker_corpus_actual_family_phrasings` — actual phrasings, not synthetic synonyms.
- **MODIFIED** `default_intent_prompt()` + `default_intent_tools()` in `skill_prompts.rs` to include the maths fragment + tools in aggregator order (mirrors weather and spotify additions).
- **MODIFIED** activations buffer: `intent.skill: "maths"` and `intent.command: "calculate" | "convert"` become recognised values. `intent.via` is `"regex"` when the parser hits, `"llm"` when Gemma's fallback hits.
- **MODIFIED** `design/ROADMAP.md` status line for S6.

### Explicitly out of scope (per ROADMAP and family-phrasing review 2026-05-21)

- Symbolic maths (no algebra, no equations).
- Currency conversion (would need a live API).
- Square roots and non-arithmetic operators (parser doesn't match → Gemma fallback's `calculate` schema only accepts `+-*/`; user hears the polite template).
- Multi-step word problems beyond what `evalexpr` handles natively.
- **Recipe scaling with implicit ingredient context** ("scale this recipe from 4 to 6 servings", "scale down from 8 to 3 portions"). The maths skill has no recipe state to scale against. Phrasings of this shape SHALL route to maths if the picker picks them, and the skill SHALL respond with the bare scale factor only ("multiply everything by 1.5") via the parser's `<num> to <num>` ratio shape; or fall through to the polite template if the parser misses. No ingredient list is maintained.

## Capabilities

### New Capabilities

- **`maths-and-conversions`** — the user can ask Radiobox for quick arithmetic results and unit conversions and hear a short spoken sentence with the answer. Picker-routed; deterministic backend; LLM is fallback-only.

### Modified Capabilities

- **`speech-understanding`** — adds the `calculate` and `convert` tool schemas + `MATHS_PROMPT_FRAGMENT` to the per-skill registration surface. The aggregator's `default_intent_prompt()` / `default_intent_tools()` extend to include them (overlay safety net per the picker-as-overlay rule).
- **`skill-routing`** — adds `maths` as a picker-advertised skill id. Picker corpus gains ~12–15 maths-labelled phrasings. The scoped-dispatch path for maths uses the new `MATHS_SCOPED_SYSTEM_PROMPT` and `tools=[calculate_schema, convert_schema]` only — same scoping discipline as weather.
- **`activations-buffer`** — adds `maths` to the recognised `intent.skill` values and `calculate` / `convert` to the recognised `intent.command` values.

## Impact

- **Code**: ~550 LOC added end to end (parser ~120, unit tables ~80 incl. gas-mark/density/semantic ovens, skill scaffold ~150, prompt/schemas ~90, tests ~110). No code removed.
- **Wire format**: existing HTTP endpoints unchanged. New `result` envelope shape on `/listen` and `/say` when MathsSkill claims:
  - calculate: `{ command: "calculate", state: "ok" | "parse_failed", expression, result, spoken }`
  - convert: `{ command: "convert", state: "ok" | "parse_failed" | "unsupported_unit", value, from_unit, to_unit, ingredient?, result, spoken }`
- **External dependencies**: new Rust crate `evalexpr` (small, no-deps arithmetic evaluator). No new external services — entirely local. No VPN involvement. No `uom` crate.
- **Configuration**: no new env vars. No new secrets. No new files on disk.
- **Deployment**: no Quadlet changes; orchestrator container picks up the new module on next image rebuild. UTM dev VM mirrors Pi via `make deploy-utm`.
- **Latency**: parser-hit path is sub-100 ms (parser microseconds + evalexpr microseconds + Piper TTS for one short sentence). Parser-miss → Gemma fallback path is bounded by the scoped LLM call (~600–900 ms warm based on probe) + TTS. Worst case is the polite-template path when Gemma also returns empty: still bounded by Piper.
- **Risk**: Low.
  - Parser shadowing real skills: not possible — MathsSkill never `claim`s (`claim` returns `None`). Routing is the picker's responsibility; the parser only runs *inside* `dispatch` after picker selection. Mis-routing a non-maths utterance to maths is bounded by the picker's existing precision tax.
  - Number-word parsing edges: "two hundred and fifty seven" beyond the lexer → parser miss → Gemma fallback handles it (already verified at 622–905 ms warm in the probe).
  - Spoken fractions: "187.5 grams" via Piper — acceptable for a kitchen helper. Ear-tested during implementation.
  - `cup` ambiguity: pinned to **metric (250 ml)** in the unit table; documented in `MATHS_PROMPT_FRAGMENT` so Gemma's fallback agrees. Family is European; reconsider only if it produces wrong answers in practice.
