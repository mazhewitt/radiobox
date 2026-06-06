## ADDED Requirements

### Requirement: Near-miss room names resolve to the closest configured zone via the LLM

When a spoken room name is not an exact configured alias, the regex claim path SHALL NOT claim (existing behaviour) and the utterance SHALL fall through to the LLM path (picker overlay or aggregator). On that path the orchestrator SHALL present the live set of configured zone canonical names to the LLM and instruct it to map the spoken room to the closest configured zone. The LLM SHALL emit a configured canonical zone name, which the orchestrator resolves with its existing strict `find_by_canonical` lookup. The spoken confirmation, which already names the resolved zone, is the user-facing safety net for a wrong snap; no separate confirmation turn is added.

The snap is best-guess: a spoken room with no exact configured match is mapped to the nearest configured zone rather than refused. If the LLM nonetheless emits a name that is not a configured zone, the orchestrator surfaces its existing UnknownEntity failure (a clean spoken error), never a wrong action.

#### Scenario: Spoken room synonym snaps to the configured zone

- **WHEN** the user says "turn the sitting room lights on", `sitting room` is not a configured alias, and `living room` is a configured zone
- **THEN** the regex path does not claim and the utterance reaches the LLM path
- **AND** the LLM is given the configured zone names and maps the room to `living room`
- **AND** the orchestrator dispatches the on command to the `living room` zone
- **AND** the spoken confirmation names `living room`

#### Scenario: LLM-emitted zone is still validated strictly

- **WHEN** the LLM emits a `zone` value that is not a configured canonical zone name
- **THEN** the orchestrator returns its existing UnknownEntity failure and dispatches no command

### Requirement: Spoken colour names resolve to the full W3C named-colour set deterministically

The colour resolver SHALL accept the complete W3C / CSS Color-4 named-colour set, resolved deterministically (no LLM) from the spoken text. It SHALL match the LONGEST run of adjacent spoken words that names a colour, so a qualified name resolves to its own distinct shade and the qualifier is never dropped — "light cyan" resolves to light cyan (#E0FFFF), NOT to "cyan"; "pale turquoise" resolves to pale turquoise, NOT "turquoise". A small set of household-spoken non-CSS colours (e.g. "amber") and ASR homophones (e.g. "see green" → sea green) SHALL also resolve. The sRGB→CIE-xy conversion is unchanged.

#### Scenario: Qualified W3C colour name keeps its qualifier

- **WHEN** the user says "set the play area lights to light cyan"
- **THEN** the resolver matches the two-word name "light cyan" (not the bare "cyan")
- **AND** the zone is set to light cyan (#E0FFFF), a distinct shade from cyan
- **AND** the spoken confirmation names "light cyan"

#### Scenario: Non-CSS household colour still resolves

- **WHEN** the user names a colour outside the CSS set that is in the household extras (e.g. "amber")
- **THEN** the resolver resolves it deterministically to its configured shade

### Requirement: Near-miss colour words normalise to the known vocabulary on a best-effort basis via the LLM

When a spoken colour, white tone, or scene is not an entry in the orchestrator's curated vocabulary, the regex claim path SHALL NOT claim and the utterance SHALL fall through to the LLM path. On that path the orchestrator SHALL present the known colour / white-tone / scene vocabulary (derived from the colour-resolution tables, not a hand-maintained copy) to the LLM and instruct it to map the colour the user named to the closest entry in that vocabulary. When the LLM emits a `description` drawn from the vocabulary, the orchestrator resolves it deterministically with its existing `colour::resolve`.

Colour normalisation is **best-effort**: the LLM (gemma-e4b) reliably maps common colour words (e.g. "banana" → "yellow") but does not reliably map the exotic long tail (measured non-deterministic on words such as "aubergine"/"ruby"/"rose"). When the LLM does NOT produce an in-vocabulary entry, the orchestrator SHALL surface its existing spoken refusal (`colour::resolve` returns `None` → a clean "don't know the colour" message) and SHALL dispatch no command — never a wrong colour. The colour-resolution math and the curated table are unchanged; only the best-effort mapping of an unknown colour word to a known vocabulary entry is delegated to the LLM.

#### Scenario: Common colour word normalises to an in-vocabulary colour

- **WHEN** the user says "set the balcony lights to banana" and `banana` is not a vocabulary entry
- **THEN** the regex path does not claim and the utterance reaches the LLM path
- **AND** the LLM is given the known colour vocabulary and maps `banana` to an in-vocabulary colour such as `yellow`
- **AND** `colour::resolve` resolves the mapped colour deterministically
- **AND** the spoken confirmation names the resolved in-vocabulary colour

#### Scenario: Un-normalised colour word degrades to a safe spoken refusal

- **WHEN** the LLM does not map the spoken colour to an in-vocabulary entry and emits the user's original word as `description`
- **THEN** `colour::resolve` returns `None` and the orchestrator surfaces its existing UnknownEntity spoken refusal
- **AND** no command is dispatched to the zone (no wrong colour is applied)

#### Scenario: Colour vocabulary presented to the LLM matches the resolution tables

- **WHEN** the colour vocabulary is assembled for the LLM tool schema
- **THEN** every name it contains is resolvable by `colour::resolve`
