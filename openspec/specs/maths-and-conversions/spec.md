# maths-and-conversions Specification

## Purpose
TBD - created by archiving change add-maths-and-conversions-skill. Update Purpose after archive.
## Requirements
### Requirement: Maths and conversions are routed via the picker as the `maths` skill

The user SHALL be able to ask Radiobox for quick arithmetic and unit conversions and hear a short spoken sentence containing the answer. Maths utterances SHALL be routed through the picker (classifier or LLM, per the active `RADIOBOX_SKILL_PICKER*` configuration) as the `maths` skill id. The `MathsSkill::claim` method SHALL return `None` for all utterances — there SHALL NOT be a closed-vocab regex claim path. The `MathsSkill::try_dispatch` method SHALL return `None` so the legacy aggregator-fallthrough path can include the maths tools as an overlay safety net without double-dispatching.

The picker's advertised-skill set SHALL include `maths` with a description suitable for the picker prompt (e.g. `"quick arithmetic and unit conversions (calculate, convert)"`). The picker corpus (`picker_aug.csv` or the equivalent loaded corpus) SHALL include between 12 and 20 maths-labelled phrasings drawn from actual family vocabulary per [`feedback_picker_corpus_actual_family_phrasings`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md); synthetic synonyms SHALL NOT be added.

#### Scenario: Picker routes a percent calculation to maths

- **WHEN** the user says "what's twenty percent of eighty"
- **THEN** the picker emits `id="maths"`
- **AND** the router calls `MathsSkill::dispatch`
- **AND** the activation record's `intent.skill` is `"maths"`

#### Scenario: Picker routes a unit conversion to maths

- **WHEN** the user says "how many cups in 500 millilitres"
- **THEN** the picker emits `id="maths"`
- **AND** the router calls `MathsSkill::dispatch`

#### Scenario: Maths utterance never claims at the regex layer

- **WHEN** any maths utterance is presented to `MathsSkill::claim`
- **THEN** the claim returns `None`
- **AND** the router proceeds to the picker phase rather than entering Claimed dispatch

### Requirement: MathsSkill dispatches via deterministic parser first, Gemma fallback second

`MathsSkill::dispatch` SHALL invoke a deterministic grammar parser before any LLM call. The parser SHALL recognise the following utterance shapes and emit either a `Command::Calculate { expression, heard_text }` or `Command::Convert { value, from_unit, to_unit, ingredient, heard_text }`:

- `<num> percent of <num>` and `<num>% of <num>` → `calculate` with `expression = "(<num>/100)*<num>"`
- `<fraction> of <num>` where `<fraction>` ∈ {`half`, `a third`, `a quarter`, `two thirds`, `three quarters`, `a fifth`, …} → `calculate` with `expression = "(<frac>)*<num>"`
- `<num> <op> <num>` where `<op>` ∈ {`plus`, `minus`, `times`, `divided by`, `+`, `-`, `*`, `/`} → `calculate` with `expression = "<num> <op-symbol> <num>"`
- `(triple|double|halve) <num> [<unit>]` → `calculate` with `expression = "3*<num>" | "2*<num>" | "<num>/2"`. The `<unit>` is ignored by `evaluate_expression` but echoed in the spoken-template `verbal-expression`.
- `<num-ratio> to <num-ratio>` (e.g. `"from 4 to 6 servings"`, `"scale down from 8 to 3 portions"`) → `calculate` with `expression = "<rhs>/<lhs>"`. The spoken template SHALL be `"multiply everything by <result>."` rather than the default `"<verbal> is <result>."`. The parser SHALL NOT attempt to store any ingredient list.
- `(how many)? <unit> in (a|one|<num>) <unit>` → `convert` with `value`, `from_unit`, `to_unit`, `ingredient = None`
- `<num> <unit> in <unit>` and `<num> <unit> to <unit>` and `convert <num> <unit> to <unit>` → `convert` with `ingredient = None`
- `(a|one|<num>) <vol-unit> of <ingredient> in <mass-unit>` and `<mass-unit> in (a|one|<num>) <vol-unit> of <ingredient>` and `how much does (a|one|<num>) <vol-unit> of <ingredient> weigh` → `convert` with `ingredient = Some(<ingredient>)`, crossing volume↔mass via the density table
- `(a|one|<num>) stick(s) (of butter)? in <mass-unit>` → `convert` with `from_unit = "stick"` and the stick alias resolving to 113 g per unit
- `(slow|moderate|hot|very hot) oven in (celsius|fahrenheit)` → `convert` with `value = 1`, `from_unit ∈ {"slow_oven", "moderate_oven", "hot_oven", "very_hot_oven"}`, `to_unit ∈ {"celsius", "fahrenheit"}`
- `<num> (F|fahrenheit|C|celsius) (in|to) gas mark` → `convert` with the temperature value, the temperature unit as `from_unit`, and `to_unit = "gas_mark"`; conversion uses the nearest-mark lookup
- `gas mark <num> (in|to) (celsius|fahrenheit)` → `convert` with `value = <num>`, `from_unit = "gas_mark"`, `to_unit ∈ {"celsius", "fahrenheit"}`

If the parser matches, the skill SHALL evaluate the resulting command directly (no Gemma call) and the activation record SHALL carry `intent.via = "regex"`.

If the parser does not match, the skill SHALL issue a scoped `ollama::chat` call with the `MATHS_SCOPED_SYSTEM_PROMPT` and `tools = [calculate_schema(), convert_schema()]` only. If Gemma returns a valid `calculate` or `convert` tool call, the skill SHALL evaluate it identically to the parser-hit path and the activation record SHALL carry `intent.via = "llm"`. If Gemma returns empty content, no tool call, or a tool call that fails parsing, the skill SHALL speak the polite-fallback template and SHALL set `state = "fallback_template"` on the result envelope; `intent.via` SHALL remain `"llm"`.

The scoped LLM call SHALL use `think: false` (consistent with [`project_ollama_hybrid_think`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_hybrid_think.md) — entity extraction, 1–2 tools).

#### Scenario: Parser handles "twenty percent of eighty" without calling Gemma

- **WHEN** `MathsSkill::dispatch` runs for utterance `"twenty percent of eighty"`
- **THEN** the parser matches the `<num> percent of <num>` shape
- **AND** the skill emits `Command::Calculate { expression: "(20/100)*80", heard_text: "twenty percent of eighty" }`
- **AND** the skill SHALL NOT issue an `ollama::chat` call for this turn
- **AND** the activation record's `intent.via` is `"regex"`

#### Scenario: Parser handles "how many cups in 500 ml"

- **WHEN** `MathsSkill::dispatch` runs for utterance `"how many cups in 500 ml"`
- **THEN** the parser emits `Command::Convert { value: 500, from_unit: "ml", to_unit: "cup", heard_text: "how many cups in 500 ml" }` (units are normalised to their canonical form)
- **AND** the activation record's `intent.via` is `"regex"`

#### Scenario: Gemma fallback handles a long-tail phrasing the parser misses

- **WHEN** `MathsSkill::dispatch` runs for utterance `"what is two thousand four hundred and seventeen divided by three"`
- **AND** the parser's number-word lexer does not recognise `"two thousand four hundred and seventeen"`
- **THEN** the skill issues a scoped `ollama::chat` call with `tools = [calculate_schema(), convert_schema()]`
- **AND** Gemma returns a `calculate` tool call with a parseable expression
- **AND** the skill evaluates that expression
- **AND** the activation record's `intent.via` is `"llm"`

#### Scenario: Gemma fallback returns empty → polite template

- **WHEN** the parser does not match and the scoped Gemma call returns empty `content` and no tool call
- **THEN** the skill speaks the polite-fallback template `"I can do arithmetic and conversions, but I didn't catch that one."`
- **AND** the result envelope's `state` is `"fallback_template"`
- **AND** the activation record's `outcome` is `"refused"`

#### Scenario: Parser handles "triple 1 and a half cups"

- **WHEN** `MathsSkill::dispatch` runs for utterance `"triple 1 and a half cups"`
- **THEN** the parser matches the multiplier-verb shape with mixed-number operand
- **AND** the skill emits `Command::Calculate { expression: "3*1.5", heard_text: "triple 1 and a half cups" }`
- **AND** the spoken template echoes the unit in the verbal expression (`"triple 1 and a half cups is 4.5."`)
- **AND** the activation record's `intent.via` is `"regex"`

#### Scenario: Parser handles "halve 350 grams"

- **WHEN** `MathsSkill::dispatch` runs for utterance `"halve 350 grams"`
- **THEN** the parser matches the multiplier-verb shape
- **AND** the skill emits `Command::Calculate { expression: "350/2", heard_text: "halve 350 grams" }`
- **AND** the spoken template echoes the unit in the verbal expression (`"halve 350 grams is 175."`)

#### Scenario: Recipe-scaling ratio shape returns the bare scale factor

- **WHEN** `MathsSkill::dispatch` runs for utterance `"scale this recipe from 4 to 6 servings"`
- **THEN** the parser matches the `<num-ratio> to <num-ratio>` shape
- **AND** the skill emits `Command::Calculate { expression: "6/4", heard_text: "scale this recipe from 4 to 6 servings" }`
- **AND** the spoken response uses the scaling template `"multiply everything by 1.5."`
- **AND** the result envelope SHALL NOT include any ingredient list
- **AND** the activation record's `intent.via` is `"regex"`

### Requirement: Arithmetic is evaluated deterministically; numbers are never LLM-computed

The `calculate` backend SHALL evaluate the `expression` field using the `evalexpr` crate (or an equivalent pure Rust arithmetic evaluator). The expression SHALL be restricted to the operators `+`, `-`, `*`, `/`, parentheses, and decimal numbers. The skill SHALL NOT call `eval()`, SHALL NOT shell out, and SHALL NOT route the expression through any LLM for computation. The LLM's role is restricted to normalising natural-language phrasings into an `expression`; the *value* of that expression is computed by the deterministic backend.

Division-by-zero, parse errors, and overflow SHALL produce a `state = "evaluation_failed"` envelope and a polite-template spoken response (`"I couldn't work that out."`).

#### Scenario: calculate("(3/4)*250") returns 187.5

- **WHEN** the skill evaluates `expression = "(3/4)*250"`
- **THEN** the backend returns `187.5`
- **AND** the spoken response contains the rounded or one-decimal-place form (`"187.5"` or `"one hundred eighty-seven point five"` via Piper)
- **AND** the result envelope's `state` is `"ok"`

#### Scenario: Division by zero is handled gracefully

- **WHEN** the skill evaluates `expression = "5/0"`
- **THEN** the backend returns an error
- **AND** the result envelope's `state` is `"evaluation_failed"`
- **AND** the spoken response is the polite template

#### Scenario: Operator precedence follows arithmetic rules

- **WHEN** the skill evaluates `expression = "3+4*5"` (for example from the Gemma fallback for utterance `"3 plus 4 times 5"`, which the binary-only parser does not match)
- **THEN** the backend returns `23`, not `35`
- **AND** the user hears the precedence-correct answer

### Requirement: Unit conversion uses a hand-rolled alias + factor table

Unit conversions SHALL be performed by a hand-rolled lookup table in [`crates/radiobox-orchestrator/src/skills/maths.rs`](../../../../crates/radiobox-orchestrator/src/skills/maths.rs) (or a sibling module). The skill SHALL NOT depend on the `uom` crate.

The table SHALL cover at minimum:

- **Mass**: `g` (canonical), `kg`, `mg`, `oz`, `lb` with aliases `gram(s)`, `grammes`, `kilogram(s)`, `milligram(s)`, `ounce(s)`, `pound(s)`. Plus `stick` as a mass alias resolving to **113 g per stick** (the family only uses it for butter; the alias is accepted unconditionally because no other ingredient is colloquially measured in sticks).
- **Volume**: `ml` (canonical), `l`, `cup`, `tbsp`, `tsp`, `fl_oz` with aliases `millilitre(s)`, `litre(s)`, `cups`, `tablespoon(s)`, `teaspoon(s)`, `fluid ounce(s)`.
- **Temperature**: `C` (canonical), `F` with aliases `celsius`, `centigrade`, `fahrenheit`. Conversion is **affine** (`(F-32) * 5/9` and `C * 9/5 + 32`), not multiplicative.
- **Distance**: `cm` (canonical), `m`, `mm`, `km`, `in`, `ft` with aliases `centimetre(s)`, `metre(s)`, `inch(es)`, `foot`, `feet`.
- **Gas mark** ↔ temperature: a fixed 9-entry stepped table (gm1=140 °C, gm2=150 °C, gm3=165 °C, gm4=180 °C, gm5=190 °C, gm6=200 °C, gm7=220 °C, gm8=230 °C, gm9=240 °C). Conversions in the °C/°F → gas mark direction SHALL pick the nearest mark (no interpolation); the gas mark → °C/°F direction SHALL return the table value exactly. Aliases: `gas_mark`, `"gas mark"`.
- **Semantic oven temperatures**: `slow_oven` = 140 °C, `moderate_oven` = 180 °C, `hot_oven` = 220 °C, `very_hot_oven` = 240 °C. These are accepted as `from_unit` only (the answer side is always a numeric temperature or gas mark). Aliases: `"slow oven"`, `"moderate oven"`, `"hot oven"`, `"very hot oven"`.

`cup` SHALL be the **metric cup** at 250 ml. The `MATHS_PROMPT_FRAGMENT` text SHALL state this so that Gemma's fallback path agrees with the parser's interpretation.

Unsupported unit pairs (e.g. asking to convert grams to litres without an ingredient — see the ingredient-density requirement below) SHALL produce `state = "unsupported_unit"` and the polite-fallback template (`"I can't convert <from> to <to>."`).

#### Scenario: Convert 200 grams to ounces

- **WHEN** the skill evaluates `Convert { value: 200, from_unit: "grams", to_unit: "ounces" }`
- **THEN** the backend normalises `"grams"` to `g` and `"ounces"` to `oz`
- **AND** the result is approximately `7.05` (200 ÷ 28.3495)
- **AND** the spoken response carries the result rounded to one decimal place

#### Scenario: Convert 350 Fahrenheit to Celsius (affine)

- **WHEN** the skill evaluates `Convert { value: 350, from_unit: "fahrenheit", to_unit: "celsius" }`
- **THEN** the backend uses the affine formula `(350 - 32) * 5/9`
- **AND** the result is approximately `176.7`
- **AND** the spoken response uses "degrees" rather than `°` symbol

#### Scenario: Cup defaults to metric (250 ml)

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "cup", to_unit: "ml" }`
- **THEN** the result is `250`, not 240 (US) or 284 (UK)

#### Scenario: Unsupported unit pair returns a graceful template

- **WHEN** the skill evaluates `Convert { value: 200, from_unit: "g", to_unit: "ml", ingredient: None }`
- **AND** the lookup table has no mass→volume entry and no ingredient was supplied
- **THEN** the result envelope's `state` is `"unsupported_unit"`
- **AND** the spoken response is the polite template

#### Scenario: Stick of butter resolves to 113 g

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "stick", to_unit: "g" }`
- **THEN** the result is `113`
- **AND** the spoken response is `"1 stick is 113 grams."`

#### Scenario: 425 F converts to gas mark

- **WHEN** the skill evaluates `Convert { value: 425, from_unit: "fahrenheit", to_unit: "gas_mark" }`
- **THEN** the backend converts 425 °F → ~218.3 °C, then picks the nearest gas mark (gm7 at 220 °C)
- **AND** the result is `7`
- **AND** the spoken response is `"425 Fahrenheit is about gas mark 7."`

#### Scenario: Gas mark 4 converts to Celsius

- **WHEN** the skill evaluates `Convert { value: 4, from_unit: "gas_mark", to_unit: "celsius" }`
- **THEN** the result is `180` (exact, from the table)
- **AND** the spoken response is `"gas mark 4 is 180 degrees Celsius."`

#### Scenario: Moderate oven converts to Celsius

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "moderate_oven", to_unit: "celsius" }`
- **THEN** the result is `180`
- **AND** the spoken response is `"a moderate oven is about 180 degrees Celsius."`

#### Scenario: Semantic oven as to_unit returns unsupported

- **WHEN** the skill evaluates `Convert { value: 180, from_unit: "celsius", to_unit: "moderate_oven" }`
- **THEN** the result envelope's `state` is `"unsupported_unit"`
- **AND** the spoken response is the polite template
- **AND** the rationale is that semantic ovens are only accepted as a `from_unit` (you ask "what does *moderate oven* mean", not "what oven label is 180 C")

### Requirement: Ingredient-density conversions cross volume↔mass when an ingredient is supplied

The `convert` tool schema SHALL include an optional `ingredient` argument (`Option<String>`). When `ingredient` is supplied and the `from_unit`/`to_unit` pair crosses volume (`ml`, `l`, `cup`, `tbsp`, `tsp`, `fl_oz`) and mass (`g`, `kg`, `mg`, `oz`, `lb`) in either direction, the conversion backend SHALL look up the ingredient's density in a fixed map and apply it.

The ingredient density map SHALL cover at minimum:

- `flour` = 125 g/cup
- `sugar` = 200 g/cup
- `brown_sugar` = 220 g/cup
- `butter` = 227 g/cup
- `oats` = 90 g/cup
- `rice` = 185 g/cup
- `honey` = 340 g/cup
- `milk` = 240 g/cup
- `water` = 240 g/cup
- `cocoa` = 100 g/cup
- `almonds` = 145 g/cup
- `salt` = 290 g/cup

Aliases ("plain flour", "all purpose flour" → `flour`; "icing sugar", "caster sugar" → `sugar`; "ground almonds" → `almonds`) SHALL normalise through the alias map. Unknown ingredients SHALL produce `state = "unsupported_ingredient"` and the polite template (`"I don't have a density for <ingredient>."`).

The deterministic parser SHALL fill the `ingredient` field when the utterance shape includes "of <ingredient>". Without an ingredient supplied, volume↔mass conversions remain `unsupported_unit` per the unit-table requirement above — `convert(1, "cup", "g", ingredient=None)` SHALL NOT silently pick water.

#### Scenario: Cup of flour weighs 125 g

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: Some("flour") }`
- **THEN** the backend uses the density entry `flour = 125 g/cup`
- **AND** the result is `125`
- **AND** the spoken response is `"1 cup of flour is 125 grams."`

#### Scenario: How many grams in a cup of butter

- **WHEN** the parser sees `"how many grams in a cup of butter"`
- **THEN** it emits `Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: Some("butter") }`
- **AND** the backend returns `227`
- **AND** the activation record's `intent.via` is `"regex"`

#### Scenario: Three quarters of a cup of sugar in grams

- **WHEN** the parser sees `"three quarters of a cup of sugar in grams"`
- **THEN** it emits `Convert { value: 0.75, from_unit: "cup", to_unit: "g", ingredient: Some("sugar") }`
- **AND** the result is `150` (0.75 × 200)

#### Scenario: Volume to mass with no ingredient is unsupported

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: None }`
- **THEN** the result envelope's `state` is `"unsupported_unit"`
- **AND** the spoken response is the polite template
- **AND** the backend SHALL NOT default to water density

#### Scenario: Unknown ingredient returns a graceful template

- **WHEN** the skill evaluates `Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: Some("polenta") }`
- **AND** `polenta` is not in the density map
- **THEN** the result envelope's `state` is `"unsupported_ingredient"`
- **AND** the spoken response is `"I don't have a density for polenta."`

### Requirement: Spoken response uses a deterministic template, not an LLM prose hop

The skill SHALL NOT invoke `ollama::chat_text` (the prose-composition seam used by `WeatherSkill`) to compose its spoken response. The spoken sentence SHALL be assembled from a deterministic template:

- For `calculate`: `"<verbal-expression> is <result>."` where `<verbal-expression>` is a readable form of the parsed phrase (e.g. `"twenty percent of eighty is 16."`; the result is a numeral).
- For `convert`: `"<value> <from-unit-plural> is <result> <to-unit-plural>."` (e.g. `"200 grams is 7.1 ounces."`).
- For evaluation failure: `"I couldn't work that out."`
- For unsupported unit pair: `"I can't convert <from> to <to>."`
- For Gemma-fallback empty response: `"I can do arithmetic and conversions, but I didn't catch that one."`

The result SHALL be spoken via `dispatch_confirmation` (the same seam as `WeatherSkill` and `ShoppingListSkill`). `SkillOutcome.confirmation` SHALL be `None` so the router does not double-speak.

#### Scenario: Calculate result is spoken via template

- **WHEN** the skill computes `expression = "(20/100)*80"` → `16` for the heard text `"twenty percent of eighty"`
- **THEN** the template produces `"twenty percent of eighty is 16."` (the result as a one-decimal-rounded numeral, which Piper speaks as "sixteen")
- **AND** `dispatch_confirmation` is invoked with that string
- **AND** the activation record's `intent.via` is `"regex"`
- **AND** no `ollama::chat_text` call is issued

#### Scenario: Convert result is spoken via template

- **WHEN** the skill converts `200 g` → `7.05 oz`
- **THEN** the template produces a one-decimal-rounded spoken form
- **AND** `dispatch_confirmation` is invoked with that string

### Requirement: Maths is included in the aggregator union as an overlay safety net

The default aggregator (`build_llm_aggregate`) SHALL register `MathsSkill::new()` so its `system_prompt_fragment()` and `tool_subset()` contribute to the aggregator's union of tools. This satisfies the picker-as-overlay rule from [`feedback_picker_as_overlay_not_replacement`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_as_overlay_not_replacement.md): ASR-degraded turns and picker-failure turns can still emit a maths tool call via the aggregator.

The aggregator's assembled prompt SHALL include `MATHS_PROMPT_FRAGMENT` and its `tools` array SHALL include `calculate_schema()` and `convert_schema()`. The order SHALL be after `SPOTIFY_PROMPT_FRAGMENT` and before `SHARED_FOOTER`.

The picker-routed scoped LLM call SHALL include **only** the maths tools — the aggregator's union SHALL NOT leak into the scoped path. This mirrors the weather-skill scoping discipline.

#### Scenario: Aggregator union includes calculate and convert tools

- **WHEN** the test `default_intent_tools()` is invoked
- **THEN** the returned tool list includes `"calculate"` and `"convert"` as `function.name` entries

#### Scenario: Scoped maths call carries only maths tools

- **WHEN** `MathsSkill::dispatch` issues the fallback `ollama::chat` call
- **THEN** the request's `tools` array has exactly two entries: `calculate` and `convert`
- **AND** no other tool name (e.g. `play_live_radio`, `weather_query`, `start_timer`) appears in the serialised tool list

### Requirement: Maths is not routed through any VPN or external service

The maths backend (parser + evalexpr + unit table) SHALL run entirely in the orchestrator's process. No HTTP request, no external API call, no resolver involvement. The skill SHALL operate identically with the UK VPN on or off, and SHALL NOT count against UK-egress rate limits.

#### Scenario: Maths works with no network

- **WHEN** the orchestrator runs with no network connectivity at all
- **AND** the user asks a parser-recognised maths question
- **THEN** the answer is computed and spoken
- **AND** the activation record's `intent.via` is `"regex"`

#### Scenario: Gemma-fallback path requires only the local Ollama

- **WHEN** the parser misses and the fallback Gemma call runs
- **THEN** the request goes to the local Ollama at `127.0.0.1:11434` (dev) or the deployed Mac Studio endpoint (production) per [`project_dev_ollama_local`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_dev_ollama_local.md)
- **AND** no UK VPN egress is involved

### Requirement: Out-of-scope queries produce a graceful refusal, not silence

When the user asks for symbolic maths, currency conversion, square roots, exponents, trigonometry, or other operations outside the supported `+-*/` arithmetic plus the unit lookup table, the skill SHALL produce a spoken polite refusal rather than silence or a thrown error.

The parser SHALL not match these utterances. The Gemma fallback's `calculate` tool schema SHALL accept only expressions of `+ - * /` and decimal numbers; if Gemma emits `sqrt(144)` or similar, the expression evaluator SHALL reject it and the skill SHALL speak the polite-template refusal.

#### Scenario: Square root request → polite template

- **WHEN** the user says "what's the square root of 144"
- **THEN** the parser does not match
- **AND** the Gemma fallback either returns empty (refusal) or returns a `calculate` call that `evalexpr` rejects
- **AND** the spoken response is the polite template of the branch taken: `"I can do arithmetic and conversions, but I didn't catch that one."` when Gemma returns empty, `"I couldn't work that out."` when `evalexpr` rejects the expression
- **AND** the activation record's `outcome` is `"refused"`

#### Scenario: Currency conversion request → polite template

- **WHEN** the user says "how many euros in 100 pounds"
- **THEN** the unit table has no GBP→EUR entry
- **AND** if the parser matches the convert shape, the unsupported-unit template plays
- **AND** the activation record's `outcome` is `"refused"`

#### Scenario: Recipe-scaling request returns only the scale factor

- **WHEN** the user says "scale this recipe from 4 to 6 servings"
- **THEN** the parser matches the `<num-ratio> to <num-ratio>` ratio shape
- **AND** the spoken response is `"multiply everything by 1.5."` — the bare scale factor only
- **AND** the skill SHALL NOT attempt to enumerate or recompute ingredient quantities
- **AND** the activation record's `outcome` is `"success"` (the maths is correct; ingredient-list scaling is the user's job)

