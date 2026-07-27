## ADDED Requirements

### Requirement: Resolver exposes a catalog-match probe

The resolver SHALL expose `GET /catalog/match?q=<text>` returning `{ "pid": string, "title": string, "score": number } | null`. The match SHALL be computed against the in-memory podcast-directory catalog using the same canonical symmetric scorer the merged search path uses (`scoreTitle`), with the most recently published entry winning an exact score tie. The endpoint SHALL return the score on every hit — the caller owns the threshold, so a decision band can change without a resolver change.

The endpoint SHALL be read-only, SHALL NOT start a browser, and SHALL NOT perform network I/O: it answers from the already-loaded catalog so it can sit on the latency-critical routing path. A request whose `q` is missing, blank, or not a single string value SHALL be rejected with HTTP 400 and the resolver's standard `{ "error": { "kind", "message" } }` envelope, before any catalog scan.

#### Scenario: A catalog title returns a scored match

- **WHEN** the orchestrator requests `GET /catalog/match?q=more or less`
- **AND** the catalog contains a "More or Less" entry
- **THEN** the response is HTTP 200 with that entry's `pid` and `title`
- **AND** `score` is a number in `[0, 1]`

#### Scenario: A non-programme query returns null

- **WHEN** the orchestrator requests `GET /catalog/match?q=billie eilish`
- **AND** no catalog title scores above zero against it
- **THEN** the response is HTTP 200 with a `null` body

#### Scenario: Duplicate titles resolve to the freshest edition

- **WHEN** the catalog holds two entries with the same title and different
  `last_publish_date` values
- **AND** a query scores both identically
- **THEN** the returned `pid` is the entry with the more recent `last_publish_date`

#### Scenario: A missing or blank query is rejected without scanning

- **WHEN** the request omits `q` or supplies only whitespace
- **THEN** the response is HTTP 400 carrying `{ "error": { "kind", "message" } }`
- **AND** no catalog scan is performed

#### Scenario: A repeated query parameter is rejected, not crashed on

- **WHEN** the request supplies `q` more than once (`?q=a&q=b`), so the parsed value is an array
- **THEN** the response is HTTP 400 with the same error envelope
- **AND** the handler does not raise a 500

#### Scenario: The probe never blocks on I/O

- **WHEN** the endpoint is called
- **THEN** it answers from the in-memory catalog only
- **AND** it issues no outbound HTTP request and starts no browser page
