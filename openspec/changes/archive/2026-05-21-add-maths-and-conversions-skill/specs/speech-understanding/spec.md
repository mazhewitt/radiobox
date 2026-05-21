## ADDED Requirements

### Requirement: Maths and conversion tools are registered in the per-skill tool surface

The `MathsSkill` SHALL contribute `MATHS_PROMPT_FRAGMENT` via `Skill::system_prompt_fragment()` and `[calculate_schema(), convert_schema()]` via `Skill::tool_subset()`. Both SHALL be defined in [`crates/radiobox-common/src/skill_prompts.rs`](../../../../crates/radiobox-common/src/skill_prompts.rs) so they are reachable from both `radiobox-voice` (default-aggregate path) and `radiobox-orchestrator` (skill-registered aggregator path) without a circular dependency.

The `calculate` tool schema SHALL declare:

- `expression`: required string. Restricted (in the description) to `+ - * /`, parentheses, and decimal numbers. The voice intent layer SHALL NOT compute the value — it emits only the expression and the orchestrator's deterministic backend evaluates it.
- `heard_text`: required string. Verbatim user transcription per the spec's universal `heard_text` requirement.

The `convert` tool schema SHALL declare:

- `value`: required number.
- `from_unit`: required string. Accepted canonical ids include the multiplicative unit families (`g`/`kg`/`mg`/`oz`/`lb`/`ml`/`l`/`cup`/`tbsp`/`tsp`/`fl_oz`/`cm`/`m`/`mm`/`km`/`in`/`ft`), the `stick` alias (= 113 g), the affine temperature units (`celsius`/`fahrenheit`), the `gas_mark` unit, and the semantic-oven aliases (`slow_oven`, `moderate_oven`, `hot_oven`, `very_hot_oven`). The schema description SHALL enumerate these so Gemma's fallback path produces valid values.
- `to_unit`: required string. Same accepted set as `from_unit`, except the semantic-oven aliases SHALL be accepted only as `from_unit` (the orchestrator rejects them as `to_unit` with `state = "unsupported_unit"` — see the maths-and-conversions capability spec).
- `ingredient`: **optional** string. When supplied, enables volume↔mass crossing via the orchestrator's ingredient-density table. Schema description names the recognised ingredients (flour, sugar, brown sugar, butter, oats, rice, honey, milk, water, cocoa, almonds, salt) and notes that unknown ingredients return a graceful refusal.
- `heard_text`: required string.

Both schemas SHALL include `heard_text` in the `required` array — the `heard_text_is_required_in_every_tool_schema` structural test SHALL pass with the maths tools added. The `ingredient` field SHALL NOT appear in `required`.

`default_intent_prompt()` SHALL include `MATHS_PROMPT_FRAGMENT` after `SPOTIFY_PROMPT_FRAGMENT` and before `SHARED_FOOTER`. `default_intent_tools()` SHALL include the maths tools in the same position. The aggregator's assembled prompt MUST therefore carry the maths tools as an overlay safety net for ASR-degraded turns and picker-failure turns per the picker-as-overlay rule.

#### Scenario: Maths tools are present in the default aggregate tool list

- **WHEN** `default_intent_tools()` is invoked
- **THEN** the returned list contains entries with `function.name` equal to `"calculate"` and `"convert"`
- **AND** both entries' `parameters.required` arrays contain `"heard_text"`

#### Scenario: Maths prompt fragment is present in the default aggregate prompt

- **WHEN** `default_intent_prompt()` is invoked
- **THEN** the returned string contains the canonical maths prompt fragment
- **AND** the fragment appears after the Spotify fragment and before the shared footer

#### Scenario: Aggregator includes the maths skill at the registered-skill level

- **WHEN** `build_llm_aggregate()` constructs the default aggregator
- **THEN** the registered skill set includes one instance of `MathsSkill`
- **AND** that instance's `tool_subset()` returns `[calculate_schema(), convert_schema()]`

### Requirement: Maths tool calls produce Command::Calculate / Command::Convert via the tool-call decoder

The voice tool-call decoder ([`crates/radiobox-voice/src/tools.rs`](../../../../crates/radiobox-voice/src/tools.rs)) SHALL recognise `calculate` and `convert` as valid tool names and decode them into the new `Command::Calculate { expression, heard_text }` and `Command::Convert { value, from_unit, to_unit, ingredient, heard_text }` variants, where `ingredient` is `Option<String>`. The `resolve` step SHALL pass these variants through as `ResolvedPlayable::Calculate { expression }` and `ResolvedPlayable::Convert { value, from_unit, to_unit, ingredient }` respectively (no entity resolution is needed — the orchestrator-side maths backend does the work).

Missing required arguments SHALL produce a tool-call decode error consistent with the existing decoder behaviour (e.g. `Command::StartTimer` missing `duration_secs`).

#### Scenario: calculate tool call decodes to Command::Calculate

- **WHEN** the decoder sees a tool call `{ name: "calculate", args: { expression: "(3/4)*250", heard_text: "three quarters of 250" } }`
- **THEN** it returns `Command::Calculate { expression: "(3/4)*250", heard_text: "three quarters of 250" }`

#### Scenario: convert tool call decodes to Command::Convert

- **WHEN** the decoder sees `{ name: "convert", args: { value: 500, from_unit: "ml", to_unit: "cups", heard_text: "how many cups in 500 ml" } }`
- **THEN** it returns `Command::Convert { value: 500, from_unit: "ml", to_unit: "cups", ingredient: None, heard_text: "how many cups in 500 ml" }`

#### Scenario: convert tool call with ingredient decodes to Command::Convert with ingredient

- **WHEN** the decoder sees `{ name: "convert", args: { value: 1, from_unit: "cup", to_unit: "g", ingredient: "flour", heard_text: "how many grams in a cup of flour" } }`
- **THEN** it returns `Command::Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: Some("flour"), heard_text: "how many grams in a cup of flour" }`

#### Scenario: convert tool call without ingredient is still valid

- **WHEN** the decoder sees a `convert` call whose `args` omits `ingredient` entirely
- **THEN** the decoder SHALL NOT error
- **AND** the returned `Command::Convert` has `ingredient: None`

#### Scenario: calculate tool call missing `expression` is a decode error

- **WHEN** the decoder sees `{ name: "calculate", args: { heard_text: "what" } }`
- **THEN** it returns an error mentioning `expression`

### Requirement: Tool schema is the single source of truth (maths)

The `calculate` and `convert` tool schemas exposed via `MathsSkill::tool_subset()` SHALL be byte-identical to the schemas surfaced via `GET /mcp/tools` (when maths is exposed on MCP) and to the schemas the voice pipeline presents to Gemma in either the scoped or aggregator paths. There SHALL be exactly one definition of each schema — defined in [`radiobox-common::skill_prompts`](../../../../crates/radiobox-common/src/skill_prompts.rs) — re-exported via the skill trait.

This requirement extends the existing "Tool schema is the single source of truth" requirement (see the same-named requirement in this spec for the baseline) to cover the maths tools.

#### Scenario: One definition site

- **WHEN** the test harness greps the workspace for `name":\s*"calculate"` and `name":\s*"convert"` in schema definitions
- **THEN** exactly one definition of each appears under `crates/radiobox-common/src/skill_prompts.rs`
- **AND** no other crate redefines either schema inline
