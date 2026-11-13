## MODIFIED Requirements

### Requirement: Resolver exposes a catalog-match probe

The resolver SHALL expose `GET /catalog/match?q=<text>` returning `{ "pid": string, "title": string, "score": number, "source": "directory" | "programmes_index" } | null`. The match SHALL be computed against both in-memory corpora — the podcast-directory catalog and the supplementary programmes index (see `content-resolution`) — using the same canonical symmetric scorer the merged search path uses (`scoreTitle`). Each corpus SHALL be scored separately with its own tie-break (directory: the most recently published entry wins an exact score tie; index: brand over series, then the more recent first broadcast, then the smaller PID) and the two SHALL NOT be merged; the higher-scoring of the two winners is returned, and an equal score across corpora goes to the directory entry, which is RSS-playable. `source` SHALL name the corpus the returned entry came from. The endpoint SHALL return the score on every hit — the caller owns the threshold, so a decision band can change without a resolver change.

The endpoint SHALL be read-only, SHALL NOT start a browser, and SHALL NOT perform network I/O: it answers from the already-loaded corpora so it can sit on the latency-critical routing path. A request whose `q` is missing, blank, or not a single string value SHALL be rejected with HTTP 400 and the resolver's standard `{ "error": { "kind", "message" } }` envelope, before any catalog scan.

#### Scenario: A catalog title returns a scored match

- **WHEN** the orchestrator requests `GET /catalog/match?q=more or less`
- **AND** the catalog contains a "More or Less" entry
- **THEN** the response is HTTP 200 with that entry's `pid` and `title`
- **AND** `score` is a number in `[0, 1]`
- **AND** `source` is `"directory"`

#### Scenario: A non-programme query returns null

- **WHEN** the orchestrator requests `GET /catalog/match?q=billie eilish`
- **AND** no title in either corpus scores above zero against it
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
- **THEN** it answers from the in-memory directory catalog and programmes index only
- **AND** it issues no outbound HTTP request and starts no browser page

#### Scenario: A title only the programmes index carries is found

- **WHEN** the orchestrator requests `GET /catalog/match?q=the world at one`
- **AND** the directory holds no such programme but the programmes index holds `World at One` (`b006qptc`)
- **THEN** the response is HTTP 200 with `pid` `b006qptc`, a `score` of at least 0.9, and `source` `"programmes_index"`

#### Scenario: An equal score across corpora goes to the directory

- **WHEN** a directory entry and a programmes-index entry score identically against the query
- **THEN** the returned entry is the directory one, with `source` `"directory"`
