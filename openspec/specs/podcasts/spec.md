# podcasts

## Purpose
Resolve and play BBC podcasts by name, preferring RSS feeds (Tier 1) and falling back to browser automation (Tier 3).
## Requirements
### Requirement: Play a podcast by name

The orchestrator SHALL resolve any on-demand audio name (curated podcast or otherwise) to a playable episode via the unified `play_audio` tool. The curated catalog SHALL function as a Tier 1 fast-path optimisation, not a hard membership gate; names absent from the catalog SHALL still be resolvable via the merged Tier 1 + Tier 3 candidate path.

#### Scenario: Play latest episode of a curated podcast via Tier 1 RSS short-circuit

- **WHEN** the user runs `radiobox play audio in-our-time` (or utters "play in our time")
- **THEN** the orchestrator routes to `play_audio` and the resolver's merged on-demand path
- **AND** the curated catalog produces a deterministic-clear Tier 1 candidate for `b006qykl`
- **AND** the resolver short-circuits Tier 3 and plays the most recent enclosure from `https://podcasts.files.bbci.co.uk/b006qykl.rss`
- **AND** no Chromium / Tier 3 round-trip is performed for this request

#### Scenario: Play a non-curated brand via the merged path

- **WHEN** the user runs `radiobox play audio "the kitchen cabinet"` (or utters the equivalent)
- **AND** "the kitchen cabinet" is not in the curated catalog
- **THEN** the resolver runs the merged Tier 1 + Tier 3 path
- **AND** the merged candidate set includes the Tier 1 entry for the brand's RSS (when the brand has a public feed)
- **AND** the orchestrator's ranker selects the correct candidate
- **AND** playback proceeds via the candidate's carried tier (Tier 1 RSS for this case), not via MediaSelector

#### Scenario: Curated catalog miss does not 404

- **WHEN** the user runs `radiobox play audio some-non-curated-show`
- **AND** the name does not match any curated catalog entry
- **THEN** the resolver SHALL NOT return HTTP 404 solely on the basis of a catalog miss
- **AND** SHALL continue with the Tier 3 leg of the merged path
- **AND** SHALL only return `unknown_entity` when the merged candidate set produces no candidate above `MIN_PLAUSIBLE`

### Requirement: Podcast name resolution

The orchestrator SHALL recognise common name variants for curated brands when the merged path's Tier 1 leg looks them up. Aliases SHALL be matched case-insensitively. The catalog SHALL NOT carry PID-self-mapping pass-through entries (e.g. `b006qykl: 'b006qykl'`); a canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^b[0-9a-z]{7}$`) at the call site.

#### Scenario: Known curated brand with aliases

- **WHEN** the user runs `radiobox play audio iot` or `radiobox play audio in-our-time`
- **THEN** both resolve, via the Tier 1 leg of the merged path, to programme ID `b006qykl`

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a self-mapping catalog entry to do so

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution

The resolver live integration test suite SHALL verify that known curated brand names resolve via the Tier 1 fast path within the unified `kind: "audio"` resolve contract.

#### Scenario: Play known curated brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "in our time" }` to `/play`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qykl`
- **AND** the resolver log SHALL include `rank_path_pre: "catalog_short_circuit"`

#### Scenario: Play second known curated brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "more or less" }` to `/play`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qshd`

#### Scenario: Unknown audio name returns 404

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "nonexistent-show-12345" }` to `/play`
- **THEN** the responder SHALL return HTTP 404
- **AND** the error SHALL have `kind: "unknown_entity"`

### Requirement: Live resolver integration test for Tier 1→3 fallback

The resolver live integration test suite SHALL verify that when the Tier 1 leg produces a deterministic-clear curated-catalog hit, the Tier 3 browser search is not contributing to the response. (Note: under the merged-search design this is enforced via short-circuit rather than fallback — the assertion is the same, no Tier 3 contribution to the chosen Tier 1 path.)

#### Scenario: Tier 1 short-circuit does not record Tier 3 attempts

- **WHEN** a known curated brand resolves via the Tier 1 short-circuit
- **THEN** the response SHALL NOT include `tried` entries for tier3
- **AND** the response SHALL indicate `source: "tier1"`

### Requirement: UTM e2e podcast fixture script

The UTM full e2e test stage SHALL include a fixture script that verifies on-demand audio playback through the complete orchestrator pipeline using the unified `play_audio` tool.

#### Scenario: UTM fixture plays audio via orchestrator /listen

- **WHEN** the UTM e2e fixture sends a pre-recorded WAV containing an on-demand audio name to the orchestrator `/listen` endpoint
- **THEN** the orchestrator SHALL respond with `ok: true` and `tool: "play_audio"`
- **AND** the result SHALL include the correct `programme_id` or title matching the spoken name
- **AND** the resolver SHALL transition to `state: "playing"` within the configured timeout

#### Scenario: UTM fixture stops audio playback

- **WHEN** the UTM e2e fixture sends a pre-recorded stop WAV to the orchestrator `/listen` endpoint after on-demand audio playback has started
- **THEN** the orchestrator SHALL respond with `ok: true` and `action: "stop"`
- **AND** the resolver SHALL transition to `state: "idle"` or `state: "stopped"` within the configured timeout
- **AND** no mpv process SHALL remain in the resolver container

#### Scenario: UTM fixture skips when WAV files are missing

- **WHEN** the required WAV fixture files are not present on the developer's laptop
- **THEN** the fixture script SHALL exit with code 0 and print a skip message
- **AND** SHALL NOT report a test failure

