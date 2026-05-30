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

### Requirement: Curated catalog source is a YAML-driven RSS-warmed cache

The curated catalog SHALL be sourced from a YAML file shipped with the resolver listing BBC programme IDs the operator wants in the Tier 1 fast path. The resolver SHALL refresh each entry's brand title and latest-episode VPID from the corresponding `https://podcasts.files.bbci.co.uk/<programme_id>.rss` feed on startup and on a recurring 1-hour interval. The cache SHALL live in memory inside the resolver process and SHALL be the only source consulted by the merged on-demand path's Tier 1 leg.

#### Scenario: YAML PIDs are warmed at startup before the listener binds

- **WHEN** the resolver process starts
- **THEN** the resolver SHALL read `resolver/podcasts.yaml`, fetch the RSS feed for every listed programme ID in parallel, and populate the in-memory catalog before the HTTP listener begins accepting traffic
- **AND** each cached entry SHALL include the canonical brand title from the RSS `<title>` element, the latest episode VPID, the latest episode title, and a `fetched_at` timestamp

#### Scenario: Periodic refresh updates the cache

- **WHEN** the resolver has been running for an hour since the last refresh
- **THEN** the refresher SHALL re-fetch the RSS feed for every YAML entry in parallel
- **AND** SHALL update the cached entry on a successful response
- **AND** SHALL leave the existing cached entry in place on a failure (transient or permanent)

#### Scenario: A YAML PID with no RSS feed is excluded from the cache

- **WHEN** the resolver warms a YAML entry whose RSS feed returns a non-2xx response or fails to parse on the very first fetch
- **THEN** the resolver SHALL log a single WARN line identifying the programme ID and the error
- **AND** the entry SHALL NOT appear in the in-memory cache for that process lifetime
- **AND** the Tier 1 leg of the merged path SHALL behave as if the entry were not in the YAML

#### Scenario: Whole-tick failure preserves the existing cache

- **WHEN** every entry's refresh fails on a single tick (e.g. BBC unreachable)
- **THEN** the existing cache contents SHALL be preserved unchanged
- **AND** the resolver SHALL continue to short-circuit on cached entries
- **AND** the next tick SHALL retry on the regular schedule

#### Scenario: A malformed YAML PID fails resolver startup

- **WHEN** an entry in `podcasts.yaml` does not match the canonical BBC programme ID regex `^b[0-9a-z]{7}$`
- **THEN** resolver startup SHALL fail loudly with an error identifying the offending entry
- **AND** the HTTP listener SHALL NOT begin accepting traffic

### Requirement: Podcast name resolution

The merged on-demand path's Tier 1 leg SHALL match the heard name against the **canonical brand title learned from each cached YAML entry's RSS feed**, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold; an entry whose title scores at or above the threshold against the heard name is eligible to short-circuit Tier 3. The catalog SHALL NOT carry alias lists. The catalog SHALL NOT carry PID-self-mapping pass-through entries; a canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^b[0-9a-z]{7}$`) at the call site.

#### Scenario: Heard name matches a cached brand title strongly enough to short-circuit

- **WHEN** the user runs `radiobox play audio in-our-time` (or utters "play in our time")
- **AND** the YAML lists `b006qykl` and the cache holds an entry with brand title "In Our Time"
- **THEN** `scoreTitle("in our time", "In Our Time")` returns at least `HIGH_CONFIDENCE`
- **AND** the Tier 1 leg returns the cached candidate
- **AND** the merged path short-circuits Tier 3

#### Scenario: Heard name does not match any cached title strongly enough

- **WHEN** the user utters a name that no cached brand title scores against at or above `HIGH_CONFIDENCE`
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a self-mapping catalog entry to do so

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution

The resolver live integration test suite SHALL verify that a known YAML-listed brand resolves via the Tier 1 fast path within the unified `kind: "audio"` resolve contract.

#### Scenario: Play known YAML brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "in our time" }` to `/play`
- **AND** `b006qykl` is listed in `resolver/podcasts.yaml`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qykl`
- **AND** the resolver log SHALL include `rank_path_pre: "catalog_short_circuit"`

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

### Requirement: Capability scope is BBC-only; the `podcast` marker noun routes Spotify

This capability SHALL cover only BBC podcast and on-demand programme resolution via BBC tier1 RSS feeds and tier3 browser fallback. It SHALL NOT cover Spotify shows, Apple podcasts, or any non-BBC podcast surface.

When the user utters the marker noun `podcast` adjacent to a target name (`the podcast <X>`, `<X> podcast`, `the <X> podcast`) or appends "on spotify" to a show name, routing SHALL be handled by the `spotify-playback` capability, not by this capability. The orchestrator SHALL NOT dispatch `play_audio` for such utterances, and the resolver's `podcasts.yaml` tier1 catalog SHALL NOT be consulted. This holds even when the named show happens to also exist in `resolver/podcasts.yaml` — the marker noun is treated as a behavioural signal (Spotify resume semantics) rather than a provider tag.

Utterances without the `podcast` marker and without "on spotify" continue to route to this capability via the existing `play_audio` tool and the resolver's merged tier1 + tier3 path, unchanged.

#### Scenario: "play in our time" routes to this capability

- **WHEN** the user utters "play in our time" with no `podcast` marker and no "on spotify"
- **THEN** the orchestrator routes via `play_audio`
- **AND** the resolver's tier1 leg SHALL short-circuit on `b006qykl` per the existing curated-catalog requirement
- **AND** this capability owns the response

#### Scenario: "play the in our time podcast" does NOT route to this capability

- **WHEN** the user utters "play the in our time podcast" or "play in our time on spotify"
- **THEN** the orchestrator routes to the `spotify-playback` capability
- **AND** no `play_audio` dispatch SHALL be made
- **AND** the resolver's `podcasts.yaml` tier1 catalog SHALL NOT be consulted
- **AND** this capability SHALL NOT be involved in the response

