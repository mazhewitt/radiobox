## 1. Wire format (radiobox-voice + radiobox-common)

- [x] 1.1 Add `Command::Calculate { expression, heard_text }` and `Command::Convert { value, from_unit, to_unit, ingredient: Option<String>, heard_text }` variants in [`crates/radiobox-voice/src/types.rs`](../../../crates/radiobox-voice/src/types.rs); extend `tool_name()` and `heard_text()` match arms (tag: mac-studio).
- [x] 1.2 Add `ResolvedPlayable::Calculate { expression }` and `ResolvedPlayable::Convert { value, from_unit, to_unit, ingredient: Option<String> }` variants in the same file (tag: mac-studio).
- [x] 1.3 Pass-through arms in [`crates/radiobox-voice/src/resolve.rs`](../../../crates/radiobox-voice/src/resolve.rs) — no entity resolution needed (tag: mac-studio).
- [x] 1.4 Add `calculate_schema()` and `convert_schema()` functions in [`crates/radiobox-common/src/skill_prompts.rs`](../../../crates/radiobox-common/src/skill_prompts.rs); both schemas list `heard_text` in `required`. The `convert` schema declares `ingredient` as **optional** (not in `required`), enumerates accepted `from_unit`/`to_unit` values (mass, volume, distance, temperature, `stick`, `gas_mark`, `slow_oven`/`moderate_oven`/`hot_oven`/`very_hot_oven`), and enumerates accepted `ingredient` names in its description (flour, sugar, brown sugar, butter, oats, rice, honey, milk, water, cocoa, almonds, salt) (tag: mac-studio).
- [x] 1.5 Add `MATHS_PROMPT_FRAGMENT` constant in the same file, with examples for percent / fraction-of / arithmetic / convert / gas mark / semantic oven / ingredient density / stick shapes and the explicit "cup = metric 250 ml" rule (tag: mac-studio).
- [x] 1.6 Add `maths_tools() -> Vec<Value>` returning `[calculate_schema(), convert_schema()]` (tag: mac-studio).
- [x] 1.7 Extend `default_intent_prompt()` and `default_intent_tools()` to include the maths fragment + tools in the position after Spotify and before `SHARED_FOOTER` (tag: mac-studio).
- [x] 1.8 Extend `tool_call_to_command` (or the equivalent decoder in [`crates/radiobox-voice/src/tools.rs`](../../../crates/radiobox-voice/src/tools.rs)) to decode `calculate` and `convert` tool calls into the new `Command` variants. Cover the missing-required-arg error case to match existing behaviour (tag: mac-studio).
- [x] 1.9 Unit tests in `radiobox-common::skill_prompts` cover: maths schemas have `heard_text` required; `default_intent_tools()` includes both tools; `maths_tools()` returns exactly two entries (tag: mac-studio).
- [x] 1.10 Unit tests in `radiobox-voice::tools` cover: round-trip decode of `calculate` + `convert` tool calls; missing-required-arg errors; **`convert` decodes correctly when `ingredient` is absent (→ `None`) and when present (→ `Some(...)`)** (tag: mac-studio).

## 2. Arithmetic backend (evalexpr)

- [x] 2.1 Add `evalexpr` to `crates/radiobox-orchestrator/Cargo.toml`; pin a recent minor version (tag: mac-studio).
- [x] 2.2 Implement `evaluate_expression(expr: &str) -> Result<f64, ArithmeticError>` as a thin wrapper over evalexpr — restricts the operator set to `+ - * /`, parens, and decimal numbers; rejects function calls (`sqrt`, etc.); maps divide-by-zero and overflow to typed errors (tag: mac-studio).
- [x] 2.3 Unit tests: `(3/4)*250 = 187.5`; `3+(4*5) = 23`; `5/0` → DivisionByZero; `sqrt(144)` → UnsupportedOperation; malformed expression → ParseError (tag: mac-studio).

## 3. Unit-conversion backend (lookup tables)

- [x] 3.1 Define `Unit` enum (or `&'static str` canonical ids) and an alias map: 25+ aliases → canonical ids covering mass / volume / temperature / distance, plus the `stick` alias (mass; resolves to 113 g), plus `gas_mark`, plus `slow_oven`/`moderate_oven`/`hot_oven`/`very_hot_oven` (tag: mac-studio).
- [x] 3.2 Implement `convert(value: f64, from: &str, to: &str, ingredient: Option<&str>) -> Result<f64, ConvertError>`: normalises both sides through the alias map; applies a per-pair factor for multiplicative pairs; applies the affine formula for temperature; dispatches gas-mark and semantic-oven branches; returns `UnsupportedUnit` for missing entries; returns `UnsupportedUnit` when semantic-oven is supplied as `to_unit` (tag: mac-studio).
- [x] 3.3 Hard-code `cup = 250 ml` (metric); document inline why (Küsnacht kitchen context) (tag: mac-studio).
- [x] 3.4 Hard-code the gas-mark table (gm1=140, gm2=150, gm3=165, gm4=180, gm5=190, gm6=200, gm7=220, gm8=230, gm9=240 °C). Implement `temp_to_gas_mark` with nearest-mark policy; `gas_mark_to_temp` returns the table value exactly (tag: mac-studio).
- [x] 3.5 Hard-code the semantic-oven map (slow=140, moderate=180, hot=220, very hot=240 °C). Implement `semantic_oven_to_temp` (from_unit only) (tag: mac-studio).
- [x] 3.6 Hard-code the ingredient density map (12 entries: flour 125, sugar 200, brown_sugar 220, butter 227, oats 90, rice 185, honey 340, milk 240, water 240, cocoa 100, almonds 145, salt 290 — all g/cup) plus an ingredient-alias map ("plain flour"/"all purpose flour" → `flour`; "icing sugar"/"caster sugar" → `sugar`; "ground almonds" → `almonds`) (tag: mac-studio).
- [x] 3.7 Implement `convert` ingredient-density branch: when from/to crosses volume↔mass and an ingredient is supplied, use density × volume-in-cups (or inverse) to compute. Return `UnsupportedIngredient` for unknown ingredients (tag: mac-studio).
- [x] 3.8 Unit tests covering each unit family (mass: 200 g → ~7.05 oz; volume: 500 ml → 2 cups; temp: 350 F → ~176.7 C; distance: 1 m → ~3.28 ft); the new branches (stick → 113 g; 425 F → gas mark 7; gas mark 4 → 180 °C; moderate_oven → 180 °C; 1 cup flour → 125 g; 0.75 cup sugar → 150 g); unsupported-pair (cup → g with `ingredient=None` → `UnsupportedUnit`); unknown ingredient → `UnsupportedIngredient`; semantic-oven as `to_unit` → `UnsupportedUnit` (tag: mac-studio).

## 4. Deterministic grammar parser

- [x] 4.1 Implement number-word lexer covering digits, "a"/"an"/"one" = 1, spelled-out integers up to "nine hundred and ninety-nine", the closed fraction set (`half`, `a third`, `a quarter`, `two thirds`, `three quarters`, `a fifth`, `two fifths`, `three fifths`, `four fifths`), and **mixed-number forms** (`"1 and a half"` → 1.5, `"two and a quarter"` → 2.25) → `f64` (tag: mac-studio).
- [x] 4.2 Implement parser shape matchers for the calculate-shapes: `<num> percent of <num>`, `<num>% of <num>`, `<frac> of <num>`, `<num> <op> <num>` with `op` in {plus, minus, times, divided by, +, -, *, /}, `(triple|double|halve) <num> [<unit>]`, `<num-ratio> to <num-ratio>` (recipe-scaling ratio shape — see spec) (tag: mac-studio).
- [x] 4.3 Implement parser shape matchers for the convert-shapes: `<num> <unit> in/to <unit>`, `(how many)? <unit> in (a|one|<num>) <unit>`, `convert <num> <unit> to <unit>`. The matchers SHALL fill `ingredient = None` for these shapes (tag: mac-studio).
- [x] 4.4 Implement ingredient-density matchers: `(a|one|<num>) <vol-unit> of <ingredient> in <mass-unit>`, `<mass-unit> in (a|one|<num>) <vol-unit> of <ingredient>`, `how much does (a|one|<num>) <vol-unit> of <ingredient> weigh`. Recognised ingredients come from the density map's keys + alias map; `<ingredient>` parsing is closed-vocab against that list (tag: mac-studio).
- [x] 4.5 Implement stick matcher: `(a|one|<num>) stick(s) (of butter)? in <mass-unit>` → `Convert { value, from_unit: "stick", to_unit, ingredient: None }` (tag: mac-studio).
- [x] 4.6 Implement semantic-oven matcher: `(slow|moderate|hot|very hot) oven in (celsius|fahrenheit)` → `Convert { value: 1, from_unit: "<named_oven>", to_unit }` (tag: mac-studio).
- [x] 4.7 Implement gas-mark matchers: `<num> (F|fahrenheit|C|celsius) (in|to) gas mark` → `Convert { value, from_unit, to_unit: "gas_mark" }`; `gas mark <num> (in|to) (celsius|fahrenheit)` → `Convert { value, from_unit: "gas_mark", to_unit }` (tag: mac-studio).
- [x] 4.8 Each matcher returns `Option<Command::Calculate | Command::Convert>` with the `heard_text` field set to the verbatim utterance (tag: mac-studio).
- [x] 4.9 Top-level `parse_maths(utterance: &str) -> Option<Command>` tries each shape in priority order. Priority: ingredient-density > stick > gas-mark > semantic-oven > recipe-scaling ratio > convert > multiplier-verb > fraction-of > percent > simple-arithmetic. Justification: more-specific shapes win over more-general shapes when both could match (e.g. "cup of flour in grams" matches both ingredient-density and bare convert; ingredient-density wins) (tag: mac-studio).
- [x] 4.10 Unit tests covering the full positive corpus from the spec scenarios + **all 15 picker-corpus phrasings** (task 6.1 below) + 10 negative-case utterances (timer, BBC, playback, weather) that MUST return `None` (tag: mac-studio).

## 5. MathsSkill orchestration

- [x] 5.1 Create [`crates/radiobox-orchestrator/src/skills/maths.rs`](../../../crates/radiobox-orchestrator/src/skills/maths.rs) with `MathsSkill` struct + `Skill<OrchestratorContext>` impl. Mirror the `WeatherSkill` skeleton: `id() = "maths"`, `description()`, `claim() = None`, `try_dispatch() = None`, `system_prompt_fragment() = Some(MATHS_PROMPT_FRAGMENT)`, `tool_subset() = maths_tools()` (tag: mac-studio).
- [x] 5.2 Define `MATHS_SCOPED_SYSTEM_PROMPT` (analogous to `WEATHER_SCOPED_SYSTEM_PROMPT`): explains both tools, restates the cup=metric rule, restates the "treat percent as /100" rule, carries the wake-phrase rule from `SHARED_FOOTER` (tag: mac-studio).
- [x] 5.3 Implement `MathsSkill::dispatch(ctx, utt, claim)`: parser first → if matched, call `dispatch_maths_command`; else scoped `ollama::chat` with `tools = maths_tools()`, `think: false`; if Gemma returns a tool call, decode + `dispatch_maths_command`; else speak the polite template + return `SkillOutcome` with `state: "fallback_template"` (tag: mac-studio).
- [x] 5.4 Implement `dispatch_maths_command(ctx, command)`: dispatches `Calculate` → `evaluate_expression` → template prose → `dispatch_confirmation`; dispatches `Convert` → `convert(.., ingredient)` → template prose → `dispatch_confirmation`. Always returns `SkillOutcome` with `confirmation: None`, `attributed_skill: Some("maths")`, and `activation_args` carrying the relevant fields (`expression` for calculate; `value`/`from_unit`/`to_unit`/`ingredient` for convert) (tag: mac-studio).
- [x] 5.5 Spoken-template functions: `calculate_template(verbal_expr, result)` → `"<verbal-expr> is <result-rounded>."`; `convert_template(value, from, result, to, ingredient)` → `"<value> <from-plural> [of <ingredient>] is <result-rounded> <to-plural>."`; **scaling template** (for recipe-scaling ratio shape) → `"multiply everything by <result>."`; **gas-mark template** → `"<from> is about gas mark <n>."` (with "about" because the °→gm direction snaps to nearest); **semantic-oven template** → `"a <slow|moderate|hot|very hot> oven is about <temp> degrees <C|F>."`; **stick template** → `"<n> stick<s> is <result> grams."`; pluralisation rule small helper (tag: mac-studio).
- [x] 5.6 Register `pub mod maths;` and `pub use maths::MathsSkill;` in [`crates/radiobox-orchestrator/src/skills/mod.rs`](../../../crates/radiobox-orchestrator/src/skills/mod.rs) (tag: mac-studio).
- [x] 5.7 Add `Box::new(MathsSkill::new())` to the skill vec in `build_llm_aggregate()` after `SpotifySkill` (tag: mac-studio).
- [x] 5.8 Add dispatch arms for `ResolvedPlayable::Calculate` and `ResolvedPlayable::Convert` to the resolved-command demux in [`crates/radiobox-orchestrator/src/voice_bridge.rs`](../../../crates/radiobox-orchestrator/src/voice_bridge.rs) (or `skills::llm_fallthrough` — confirm at implementation time by grepping for `ResolvedPlayable::WeatherQuery`) (tag: mac-studio).
- [x] 5.9 Unit tests in `skills::maths::tests`: parser-hit produces `intent.via = "regex"` and no Ollama call (mock `ollama::chat` to assert non-invocation); Gemma-fallback path is exercised when parser misses (mock returns a valid tool call); empty Gemma response → polite template; evalexpr failure → polite template; unsupported unit → polite template (tag: mac-studio).
- [x] 5.10 Snapshot test that the aggregator's assembled prompt + tool list still matches a refreshed baseline (extend the existing `assembled_prompt_matches_pre_s25_baseline`-style snapshot to include maths after Spotify) (tag: mac-studio).

## 6. Picker corpus + router integration

- [x] 6.1 Identify the picker corpus file (`picker_aug.csv` or wherever the loaded labelled corpus lives — grep `RADIOBOX_SKILL_PICKER`, `picker_weights.json`, classifier loader); add **exactly the 15 maths-labelled family phrasings** below (sampled from the family-phrasing review on 2026-05-21 to cover every parser branch). Per [`feedback_picker_corpus_actual_family_phrasings`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md) — these are real phrasings, not synthetic synonyms (tag: mac-studio):
  1. `what's 350 fahrenheit in celsius` *(temperature, verb-prefix)*
  2. `180 c to fahrenheit` *(temperature, no verb)*
  3. `what's gas mark 4 in celsius` *(gas mark → temperature)*
  4. `what's a moderate oven in celsius` *(semantic oven)*
  5. `how many ml in a cup` *(volume, how-many shape)*
  6. `convert two cups to millilitres` *(volume, word number)*
  7. `how many ml in a fluid ounce` *(volume, compound unit)*
  8. `what's a stick of butter in grams` *(stick alias)*
  9. `how many grams in an ounce` *(mass, how-many shape)*
  10. `how much does a cup of flour weigh` *(ingredient density, "how much does X weigh")*
  11. `how many grams in a cup of butter` *(ingredient density, "how many in")*
  12. `halve 350 grams` *(multiplier verb halve)*
  13. `triple 1 and a half cups` *(multiplier verb triple, mixed number)*
  14. `what's a third of 500` *(fraction-of, no unit)*
  15. `what's 60 percent of 400 ml` *(percent, with unit)*
- [x] 6.2 Retrain the classifier weights (or document that the LLM-picker path covers maths without retrain). Verify `maths` appears in the loaded weights' class list (tag: mac-studio).
- [x] 6.3 Router-tests update in [`crates/radiobox-orchestrator/src/skills/router_tests.rs`](../../../crates/radiobox-orchestrator/src/skills/router_tests.rs): assert that the picker, when given a maths utterance, returns `id = "maths"` with non-trivial confidence (tag: mac-studio).
- [x] 6.4 Add maths utterances to the corpus routing matrix in [`crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs`](../../../crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs) (tag: mac-studio).

## 7. Activations buffer

- [x] 7.1 Extend any structural test that enumerates the recognised `intent.skill` values to include `"maths"` and the recognised `intent.command` values to include `"calculate"` and `"convert"` (tag: mac-studio).
- [x] 7.2 Add integration coverage that an end-to-end maths turn (parser-hit and Gemma-fallback) produces the expected activation record shape from the spec scenarios. Cover at minimum: percent parser-hit (`intent.via=regex`), long-tail Gemma-fallback (`intent.via=llm`), ingredient-density turn (`intent.args.ingredient` present), gas-mark turn (`intent.args.from_unit="gas_mark"` or `to_unit="gas_mark"`), recipe-scaling ratio turn (`intent.args.expression` like `"6/4"` and `outcome="success"`) (tag: mac-studio).

## 8. Build, deploy, validate

- [x] 8.1 `cargo fmt` + `cargo clippy -p radiobox-orchestrator -p radiobox-voice -p radiobox-common` — no warnings (tag: mac-studio). [No new clippy warnings in maths code; the manual-range-contains lint in `units.rs` was fixed inline. Pre-existing warnings (picker `raw`/`kind` unused fields, etc.) are unrelated to this slice.]
- [x] 8.2 `make test-local` passes (tag: mac-studio).
- [x] 8.3 `make test-from-scratch-deployment` SKIPPED — no Quadlet / ansible changes in this slice. Confirm by grep (tag: mac-studio). [`git diff --stat HEAD -- 'deploy/**' '*.container' '*.network' '*.volume' '*.yml' '*.yaml'` is empty.]
- [x] 8.4 `make deploy-utm` ships the updated orchestrator container to the UTM dev VM. Verify via `journalctl -u radiobox-orchestrator` shows the new skill registered at boot (tag: vm). [Deployed to Pi 2026-05-21; user confirmed all probes pass.]
- [x] 8.5 Manual voice probe on UTM: speak each of the 15 picker-corpus phrasings (task 6.1) plus `"twenty percent of eighty"`, `"what's the square root of 144"` (negative — polite template expected), `"scale this recipe from 4 to 6 servings"` (ratio shape — expects `"multiply everything by 1.5"`); confirm spoken answer matches expectation, activation record `intent.via` is correct (regex vs llm), and ingredient-density turns carry `intent.args.ingredient` (tag: vm). [User confirmed on Pi.]
- [x] 8.6 Ear-test the spoken numbers for clarity ("187.5", "7.05") — if Piper produces unintelligible output for any, file a follow-up scratch issue under `.scratch/maths-spoken-numbers/` rather than blocking the slice (tag: vm). [User confirmed on Pi.]

## 9. Roadmap + memory

- [x] 9.1 Update [`design/ROADMAP.md`](../../../design/ROADMAP.md) S6 status line: shipped, link to this change (tag: mac-studio).
- [x] 9.2 Save a memory entry under `feedback_` or `project_` documenting the `gemma4:e4b` bare-"percent" refusal finding so any future skill that hits the same pattern can route around it (tag: mac-studio). [Saved as `project_gemma_e4b_bare_percent_refusal.md`.]
