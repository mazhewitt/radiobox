## ADDED Requirements

### Requirement: Answers continue into the next embedded year

When the current year's YAML has no date on or after `today` for a municipal stream, the skill SHALL answer from the following year's YAML if one is embedded. This applies to every calendar-backed question: "next <stream>", "next collection" across streams, today/tomorrow/weekday yes-no questions, and "how many <stream> days this month?". Each year's rules (Kehricht weekdays and skipped days, Grüngut winter dates, Laub window) SHALL only produce dates inside that year. "How many <stream> days this month?" SHALL keep counting only the current month.

#### Scenario: Next Karton after the last date of the year
- **WHEN** today is 2026-12-04, past the last 2026 Karton date (2026-12-03), and `kuesnacht_2027.yaml` is embedded
- **THEN** the skill answers with 2027-01-14

#### Scenario: Refuse across New Year skips the New Year holiday
- **WHEN** today is Wednesday 2026-12-30 and the user asks for the next refuse collection
- **THEN** the skill answers Tuesday 2027-01-05 — Friday 2027-01-01 is a 2027 skipped day

#### Scenario: Next collection on New Year's Eve
- **WHEN** today is 2026-12-31 and the user asks "what's the next collection?"
- **THEN** the skill names a 2027 date, not the freshness failure

#### Scenario: Count-month on the last day of the year
- **WHEN** today is 2026-12-31 and the user asks "how many cardboard days this month?"
- **THEN** the skill replies that there are no more cardboard pickups this month — January 2027 dates are not counted and no freshness failure is spoken

#### Scenario: Year chosen when the question is asked
- **WHEN** the orchestrator started in December 2026 and the user asks on 2027-01-04 for the next refuse collection, with no restart in between
- **THEN** the skill answers from the 2027 YAML (Tuesday 2027-01-05)

#### Scenario: No next-year file still gives the freshness failure
- **WHEN** today is 2027-12-28, past the last 2027 Karton date (2027-12-09), and no 2028 YAML is embedded
- **THEN** the skill replies "I don't have collection dates after 2027-12-09. The waste calendar needs updating for 2028."

## MODIFIED Requirements

### Requirement: Schedule data is loaded per stream — embedded YAML for municipal streams, live API for Mr. Green

The skill SHALL load schedule data via a per-stream `StreamLoader` abstraction:

- **Municipal streams** (`karton`, `papier`, `kehricht`, `gruengut`, `christbaum`, `laub`): loaded from `crates/radiobox-orchestrator/data/waste/kuesnacht_YYYY.yaml` via `include_str!`. Every embedded year's file SHALL be loaded at orchestrator startup, and the year SHALL be selected from the date each question is asked, not once at startup. There SHALL be one YAML file per calendar year, hand-curated against the municipal PDF. Behaviour for these streams is unchanged from the previously-shipped requirement.
- **Mr. Green** (`mr_green`): loaded on every dispatch via `POST https://api-service.mr-green.ch/api/system/pickup-dates` with body `{"zip":"8700","type":"biweekly"}`. The skill MUST NOT cache the response between queries. The skill MUST NOT precompute, embed, or persist any Mr. Green dates. The `zip` and `type` values SHALL be compiled-in constants. The HTTPS request MUST use the orchestrator's default outbound network (NOT gluetun) — Mr. Green is a Swiss service.

#### Scenario: Current-year YAML present
- **WHEN** the orchestrator starts in 2026 and `kuesnacht_2026.yaml` is embedded
- **THEN** the municipal streams load and are available for queries

#### Scenario: Current-year YAML missing
- **WHEN** the orchestrator starts in a year for which no embedded YAML exists
- **THEN** the orchestrator MUST log a startup warning naming the missing file, and queries for municipal streams MUST reply with the freshness-failure message defined below
- **AND** Mr. Green queries MUST continue to work (the API has no dependency on the YAML)

#### Scenario: Next year's YAML missing late in the year
- **WHEN** the orchestrator starts in November or December and no embedded YAML exists for the following year
- **THEN** the orchestrator MUST log a startup warning naming the missing next-year file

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

- **YAML-exhausted (municipal)**: when `today` is later than the last date the loaded YAML can answer for a given municipal stream (or for any municipal stream, in the cross-stream case), the skill MUST reply with a message that names the last covered date and explicitly states that the calendar needs updating. When the following year's YAML is embedded, the answer comes from it (see "Answers continue into the next embedded year") and this failure does not apply. The reply MUST NOT guess, extrapolate, or roll over into a year that has no embedded YAML.
- **Mr. Green network failure**: when the Mr. Green API call times out, returns non-200, returns malformed JSON, or returns an empty `data` array, a Mr.-Green-specific query MUST reply "I can't reach Mr. Green right now". The skill MUST NOT fall back to LLM-guessed dates, MUST NOT extrapolate from a previously-seen response, and MUST NOT return a stale answer.
- **Mr. Green failure during cross-stream `next_any`**: when the API fails during a "what's the next collection?" query, the skill MUST answer with the soonest *municipal* date, plus a one-line acknowledgement that Mr. Green data was unavailable. The cross-stream answer MUST NOT fail outright when only Mr. Green is unreachable.

Failure isolation: a Mr. Green API outage MUST NOT affect municipal-stream answers.

#### Scenario: Karton — past end of year
- **WHEN** today is 2027-01-05 and only `kuesnacht_2026.yaml` is embedded
- **THEN** the skill replies "I don't have collection dates after 2026-12-03. The waste calendar needs updating for 2027." (or analogous prose)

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
