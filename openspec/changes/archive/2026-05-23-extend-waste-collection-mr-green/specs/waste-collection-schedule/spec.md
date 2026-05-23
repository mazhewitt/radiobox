## MODIFIED Requirements

### Requirement: Skill answers "next collection" questions for known streams

The orchestrator SHALL expose a `waste_collection` skill that answers spoken questions of the form "when is the next <stream> collection?", "is <stream> today/tomorrow?", and "how many <stream> days this month?" using per-stream date sources. Supported streams MUST include: cardboard (`karton`), paper (`papier`), refuse (`kehricht`), green/garden waste (`gruengut`), Christmas tree (`christbaum`), leaves (`laub`), and Mr. Green private recycling pickup (`mr_green`). The skill MUST also answer "what's the next collection?" by returning the soonest upcoming date across all streams, including `mr_green`.

#### Scenario: Specific stream — future date in same year
- **WHEN** the loaded schedule covers today, and the next cardboard collection is on a future Thursday
- **THEN** the skill replies with the stream name, weekday, and date (e.g. "Cardboard collection is next Thursday, the 2nd of July")

#### Scenario: Specific stream — collection is today
- **WHEN** today matches a scheduled collection date for the requested stream
- **THEN** the reply MUST state that the collection is today, naming the weekday

#### Scenario: Specific stream — collection is tomorrow
- **WHEN** tomorrow matches a scheduled collection date for the requested stream
- **THEN** the reply MUST state that the collection is tomorrow, naming the weekday and date

#### Scenario: "Next collection" with no stream specified — includes Mr. Green
- **WHEN** the user asks "what's the next collection?" (no stream named)
- **AND** the soonest upcoming date across all streams is a Mr. Green date
- **THEN** the reply MUST name Mr. Green and the date

#### Scenario: "Next collection" with no stream specified — municipal wins
- **WHEN** the user asks "what's the next collection?" (no stream named)
- **AND** the soonest upcoming date is a municipal stream (e.g. cardboard)
- **THEN** the reply MUST name that stream and the date

#### Scenario: Yes/no — "is cardboard tomorrow?"
- **WHEN** the user asks whether a specific stream is being collected today or tomorrow
- **THEN** the reply MUST be a direct yes/no, and on a "no" MUST include the next actual date for that stream

#### Scenario: Yes/no — "is Mr Green day on Monday?"
- **WHEN** the user asks whether `mr_green` falls on a named weekday
- **AND** an upcoming Monday within the API-returned window matches a Mr. Green date
- **THEN** the reply is "yes" and names the specific Monday's date

#### Scenario: Yes/no — "is Mr Green day on Tuesday?" with no match
- **WHEN** the user asks whether `mr_green` falls on a named weekday
- **AND** no upcoming weekday within the API-returned window matches
- **THEN** the reply is "no" and MUST name the next actual Mr. Green date

### Requirement: Resolver uses deterministic date arithmetic, no LLM in the runtime path

The skill SHALL compute the next collection date using pure Rust date arithmetic. The runtime query path MUST NOT invoke any language model. Date computation rules:

- For absolute-date municipal streams (`karton`, `papier`, `christbaum`, `sonderabfall_kuesnacht`): pick the first listed date `>= today`.
- For `kehricht`: pick the next date matching the configured weekdays from `today`, skipping any date in the `skipped` list.
- For `gruengut`: if today's month is in `weekly_months`, pick the next configured weekday; otherwise, pick the next date from the `winter_dates` list, falling forward into `weekly_months` if exhausted.
- For `laub`: same as `gruengut`, but restrict candidates to dates inside the configured `window`.
- For `mr_green`: parse the API's German date strings (`"30. Mai 2026"` → `NaiveDate(2026-05-30)`) using a deterministic 12-entry DE month-name table, then pick the first parsed date `>= today`.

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

#### Scenario: Mr. Green DE date parsing
- **WHEN** the API returns `"08. Juni 2026"`
- **THEN** the parser yields `NaiveDate(2026-06-08)`

#### Scenario: Mr. Green next-date pick
- **WHEN** today is 2026-05-23 and the API returns `["30. Mai 2026", "08. Juni 2026", …]`
- **THEN** the resolver returns `2026-05-30`

### Requirement: Vocabulary mapping accepts English and German family phrasings

The skill SHALL recognise both English and German tokens for each stream. The minimum supported tokens per stream are:

- `karton`: cardboard, karton
- `papier`: paper, papier
- `kehricht`: rubbish, bins, bin day, garbage, trash, kehricht, müll, abfall
- `gruengut`: green waste, garden waste, compost, grüngut, bio, bioabfall
- `christbaum`: christmas tree, christbaum, tannenbaum
- `laub`: leaves, leaf, laub, laubabfuhr
- `mr_green`: mr green, mr. green, mister green (case-insensitive); DE: Mr Green Tag, Mr Green Abholung

The Mr. Green vocabulary MUST require the literal brand-name token. A bare phrase like "when is the next pickup?" with no stream noun and no brand name MUST NOT resolve to `mr_green` — it MUST either resolve to the cross-stream `next_any` query (if the phrasing matches) or fail to claim.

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

#### Scenario: Mr. Green EN phrasing
- **WHEN** the user says "when is the next Mr Green day?"
- **THEN** the skill resolves stream=mr_green and answers

#### Scenario: Mr. Green DE phrasing
- **WHEN** the user says "wann ist die nächste Mr Green Abholung?"
- **THEN** the skill resolves stream=mr_green and answers

#### Scenario: Brand-name-less generic phrasing — cross-stream
- **WHEN** the user says "what's the next pickup?" (no brand, no stream noun)
- **THEN** the skill resolves to `next_any` (cross-stream) — NOT to `mr_green`

## REMOVED Requirements

### Requirement: Schedule data is loaded from a year-stamped YAML embedded at build time

**Reason:** Superseded by per-stream loader abstraction — Mr. Green's live-API source can't be expressed under a YAML-only requirement.
**Migration:** No data migration; the embedded YAML logic moves behind `EmbeddedYamlLoader`. New requirement "Schedule data is loaded per stream" replaces it.

### Requirement: Skill replies with a visible freshness failure when today is past the loaded calendar

**Reason:** Widened to cover three distinct failure modes (YAML-exhausted, Mr. Green network failure, Mr. Green failure during cross-stream `next_any`). Single "past the calendar" framing no longer captures the contract.
**Migration:** Spoken-response text for the YAML-exhausted case is unchanged; new requirement "Skill replies with a visible freshness failure when data is unavailable" replaces it.

## ADDED Requirements

### Requirement: Schedule data is loaded per stream — embedded YAML for municipal streams, live API for Mr. Green

The skill SHALL load schedule data via a per-stream `StreamLoader` abstraction:

- **Municipal streams** (`karton`, `papier`, `kehricht`, `gruengut`, `christbaum`, `laub`): loaded from `crates/radiobox-orchestrator/data/waste/kuesnacht_YYYY.yaml` via `include_str!`. The file MUST be selected by the current calendar year at orchestrator startup. There SHALL be one YAML file per calendar year, hand-curated against the municipal PDF. Behaviour for these streams is unchanged from the previously-shipped requirement.
- **Mr. Green** (`mr_green`): loaded on every dispatch via `POST https://api-service.mr-green.ch/api/system/pickup-dates` with body `{"zip":"8700","type":"biweekly"}`. The skill MUST NOT cache the response between queries. The skill MUST NOT precompute, embed, or persist any Mr. Green dates. The `zip` and `type` values SHALL be compiled-in constants. The HTTPS request MUST use the orchestrator's default outbound network (NOT gluetun) — Mr. Green is a Swiss service.

#### Scenario: Current-year YAML present
- **WHEN** the orchestrator starts in 2026 and `kuesnacht_2026.yaml` is embedded
- **THEN** the municipal streams load and are available for queries

#### Scenario: Current-year YAML missing
- **WHEN** the orchestrator starts in a year for which no embedded YAML exists
- **THEN** the orchestrator MUST log a startup warning naming the missing file, and queries for municipal streams MUST reply with the freshness-failure message defined below
- **AND** Mr. Green queries MUST continue to work (the API has no dependency on the YAML)

#### Scenario: Malformed YAML
- **WHEN** an embedded YAML fails to parse at startup
- **THEN** the build or startup MUST fail loud — a malformed schedule MUST NOT be silently treated as empty

#### Scenario: Fresh Mr. Green API call on every query
- **WHEN** the user asks two Mr. Green queries 60 seconds apart
- **THEN** the skill issues two independent HTTP POSTs to the Mr. Green API — no in-memory or on-disk cache is consulted

#### Scenario: Mr. Green request body is hardcoded
- **WHEN** the skill dispatches a Mr. Green API call
- **THEN** the request body is exactly `{"zip":"8700","type":"biweekly"}` regardless of utterance content

#### Scenario: Mr. Green outbound path bypasses gluetun
- **WHEN** the orchestrator runs in its Podman container
- **THEN** the Mr. Green HTTPS call uses the container's default outbound network, not the gluetun-routed BBC HTTP client

### Requirement: Skill replies with a visible freshness failure when data is unavailable

The skill MUST distinguish three failure modes and reply accordingly:

- **YAML-exhausted (municipal)**: when `today` is later than the last date the loaded YAML can answer for a given municipal stream (or for any municipal stream, in the cross-stream case), the skill MUST reply with a message that names the last covered date and explicitly states that the calendar needs updating. The reply MUST NOT guess, extrapolate, or roll over into the next year.
- **Mr. Green network failure**: when the Mr. Green API call times out, returns non-200, returns malformed JSON, or returns an empty `data` array, a Mr.-Green-specific query MUST reply "I can't reach Mr. Green right now". The skill MUST NOT fall back to LLM-guessed dates, MUST NOT extrapolate from a previously-seen response, and MUST NOT return a stale answer.
- **Mr. Green failure during cross-stream `next_any`**: when the API fails during a "what's the next collection?" query, the skill MUST answer with the soonest *municipal* date, plus a one-line acknowledgement that Mr. Green data was unavailable. The cross-stream answer MUST NOT fail outright when only Mr. Green is unreachable.

Failure isolation: a Mr. Green API outage MUST NOT affect municipal-stream answers.

#### Scenario: Karton — past end of year
- **WHEN** today is 2027-01-05 and only `kuesnacht_2026.yaml` is embedded
- **THEN** the skill replies "I don't have collection dates after 2026-12-10. The waste calendar needs updating for 2027." (or analogous prose)

#### Scenario: `next_any` — all municipal streams exhausted but Mr. Green is current
- **WHEN** today is past the last scheduled date for every municipal stream, and the Mr. Green API returns valid future dates
- **THEN** the skill replies with the next Mr. Green date, not the YAML-exhausted message

#### Scenario: Mr. Green — network timeout
- **WHEN** the Mr. Green API call times out and the user asked a Mr.-Green-specific query
- **THEN** the skill replies "I can't reach Mr. Green right now" — no date is named

#### Scenario: Mr. Green — non-200 response
- **WHEN** the Mr. Green API returns 500 and the user asked a Mr.-Green-specific query
- **THEN** the skill replies with the same failure message — no LLM fallback is invoked

#### Scenario: Mr. Green — empty data array
- **WHEN** the API returns `{"success":true,"data":[]}`
- **THEN** Mr.-Green-specific queries reply with the failure message — never silently treated as "no upcoming pickups"

#### Scenario: Failure isolation — Mr. Green down does not break cardboard query
- **WHEN** the Mr. Green API is unreachable and the user asks "when is the next cardboard collection?"
- **THEN** the skill answers normally from the embedded YAML — no Mr. Green failure surfaces in the reply

#### Scenario: `next_any` — Mr. Green API failure with municipal data available
- **WHEN** the user asks "what's the next collection?" and the Mr. Green API fails
- **AND** the embedded YAML has future municipal dates
- **THEN** the reply names the soonest municipal date and adds a one-line acknowledgement (e.g. "…and I couldn't check Mr. Green just now")

### Requirement: Skill answers "how many <stream> days this month?" for every supported stream

The skill SHALL support a **count-month** phrasing — "how many <stream> days/pickups/collections this month?", "wie viele <stream>-Tage in diesem Monat?" — for every stream that has a vocabulary entry, including `mr_green`. The reply MUST state the count and list each date that falls in the current calendar month, with weekdays.

The count-month behaviour falls naturally out of the per-stream date lists; suppressing it for a subset of streams would require explicit code and provides no user benefit.

#### Scenario: Count-month — Mr. Green with multiple dates in current month
- **WHEN** today is 2026-05-23 and the API returns dates including 2026-05-30 (no other May dates)
- **AND** the user asks "how many Mr Green days this month?"
- **THEN** the reply states "1" and names Saturday, May 30th

#### Scenario: Count-month — Mr. Green with zero dates in current month
- **WHEN** today is 2026-05-31 and no remaining May date is returned by the API
- **AND** the user asks "how many Mr Green days this month?"
- **THEN** the reply states there are no more Mr. Green pickups in the current month

#### Scenario: Count-month — works for municipal streams too
- **WHEN** the user asks "how many cardboard pickups this month?" and one cardboard date falls in the current month
- **THEN** the reply states "1" and names the date

#### Scenario: Count-month — failure isolation for Mr. Green
- **WHEN** the Mr. Green API is unreachable and the user asks "how many Mr Green days this month?"
- **THEN** the reply is the Mr. Green network-failure message (not the count-zero message)
