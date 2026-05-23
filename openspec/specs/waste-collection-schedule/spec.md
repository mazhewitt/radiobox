# waste-collection-schedule Specification

## Purpose
TBD - created by archiving change add-waste-collection-skill. Update Purpose after archive.
## Requirements
### Requirement: Skill answers "next collection" questions for known streams

The orchestrator SHALL expose a `waste_collection` skill that answers spoken questions of the form "when is the next <stream> collection?" using a hand-curated, year-stamped municipal calendar embedded in the orchestrator binary. Supported streams MUST include: cardboard (`karton`), paper (`papier`), refuse (`kehricht`), green/garden waste (`gruengut`), Christmas tree (`christbaum`), and leaves (`laub`). The skill MUST also answer "what's the next collection?" by returning the soonest upcoming date across all streams.

#### Scenario: Specific stream — future date in same year
- **WHEN** the loaded calendar covers today, and the next cardboard collection is on a future Thursday
- **THEN** the skill replies with the stream name, weekday, and date (e.g. "Cardboard collection is next Thursday, the 2nd of July")

#### Scenario: Specific stream — collection is today
- **WHEN** today matches a scheduled collection date for the requested stream
- **THEN** the reply MUST state that the collection is today, naming the weekday

#### Scenario: Specific stream — collection is tomorrow
- **WHEN** tomorrow matches a scheduled collection date for the requested stream
- **THEN** the reply MUST state that the collection is tomorrow, naming the weekday and date

#### Scenario: "Next collection" with no stream specified
- **WHEN** the user asks "what's the next collection?" (no stream named)
- **THEN** the skill MUST return the soonest upcoming collection across all configured streams, naming both the stream and the date

#### Scenario: Yes/no — "is cardboard tomorrow?"
- **WHEN** the user asks whether a specific stream is being collected today or tomorrow
- **THEN** the reply MUST be a direct yes/no, and on a "no" MUST include the next actual date for that stream

### Requirement: Schedule data is loaded from a year-stamped YAML embedded at build time

The skill SHALL load its schedule from `crates/radiobox-orchestrator/data/waste/kuesnacht_YYYY.yaml`, embedded via `include_str!`. The file MUST be selected by the current calendar year at orchestrator startup. There SHALL be one YAML file per calendar year, hand-curated against the municipal PDF.

#### Scenario: Current-year YAML present
- **WHEN** the orchestrator starts in 2026 and `kuesnacht_2026.yaml` is embedded
- **THEN** the skill loads the schedule and is available for queries

#### Scenario: Current-year YAML missing
- **WHEN** the orchestrator starts in a year for which no embedded YAML exists
- **THEN** the orchestrator MUST log a startup warning naming the missing file, and the skill MUST reply to every query with the freshness-failure message defined below

#### Scenario: Malformed YAML
- **WHEN** an embedded YAML fails to parse at startup
- **THEN** the build or startup MUST fail loud — a malformed schedule MUST NOT be silently treated as empty

### Requirement: Resolver uses deterministic date arithmetic, no LLM in the runtime path

The skill SHALL compute the next collection date using pure Rust date arithmetic. The runtime query path MUST NOT invoke any language model. Date computation rules:

- For absolute-date streams (`karton`, `papier`, `christbaum`, `sonderabfall_kuesnacht`): pick the first listed date `>= today`.
- For `kehricht`: pick the next date matching the configured weekdays from `today`, skipping any date in the `skipped` list.
- For `gruengut`: if today's month is in `weekly_months`, pick the next configured weekday; otherwise, pick the next date from the `winter_dates` list, falling forward into `weekly_months` if exhausted.
- For `laub`: same as `gruengut`, but restrict candidates to dates inside the configured `window`.

#### Scenario: Karton absolute lookup
- **WHEN** today is 2026-05-23 (Saturday) and Karton dates include 2026-05-21 and 2026-07-02
- **THEN** the resolver returns 2026-07-02

#### Scenario: Kehricht skips holiday
- **WHEN** today is 2026-04-02 (Thursday) and 2026-04-03 (Friday) is in the `skipped` list
- **THEN** the resolver returns the next Tuesday or Friday after 2026-04-03 that is not skipped

#### Scenario: Grüngut winter biweekly
- **WHEN** today is 2026-01-10 and the winter dates list includes 2026-01-21
- **THEN** the resolver returns 2026-01-21, not the nearest Wednesday

#### Scenario: Grüngut winter-to-summer transition
- **WHEN** today is 2026-02-25 and February winter dates are exhausted
- **THEN** the resolver returns the first Wednesday of March

### Requirement: Skill replies with a visible freshness failure when today is past the loaded calendar

When `today` is later than the last date the loaded YAML can answer for a given stream (or for any stream, in the `next_any` case), the skill MUST reply with a message that names the last covered date and explicitly states that the calendar needs updating. The reply MUST NOT guess, extrapolate, or roll over into the next year.

#### Scenario: Karton — past end of year
- **WHEN** today is 2027-01-05 and only `kuesnacht_2026.yaml` is embedded
- **THEN** the skill replies "I don't have collection dates after 2026-12-10. The waste calendar needs updating for 2027." (or analogous prose)

#### Scenario: `next_any` — all streams exhausted
- **WHEN** today is past the last scheduled date for every stream
- **THEN** the skill replies with the freshness-failure message, not a fabricated date

### Requirement: Vocabulary mapping accepts English and German family phrasings

The skill SHALL recognise both English and German tokens for each stream. The minimum supported tokens per stream are:

- `karton`: cardboard, karton
- `papier`: paper, papier
- `kehricht`: rubbish, bins, bin day, garbage, trash, kehricht, müll, abfall
- `gruengut`: green waste, garden waste, compost, grüngut, bio, bioabfall
- `christbaum`: christmas tree, christbaum, tannenbaum
- `laub`: leaves, leaf, laub, laubabfuhr

Additional family phrasings SHALL be added to the picker corpus when they actually occur in real usage, not pre-emptively from synthetic synonym lists.

#### Scenario: English phrasing
- **WHEN** the user says "when is the next cardboard collection?"
- **THEN** the skill resolves stream=karton and answers

#### Scenario: German phrasing
- **WHEN** the user says "wann ist die nächste Kartonsammlung?"
- **THEN** the skill resolves stream=karton and answers

#### Scenario: Slang / colloquial phrasing
- **WHEN** the user says "when's the next bin day?"
- **THEN** the skill resolves stream=kehricht and answers

