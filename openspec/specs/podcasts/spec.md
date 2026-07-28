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

### Requirement: Catalog source is the BBC podcast directory

The Tier 1 **RSS-backed** catalog SHALL be sourced from the BBC podcast directory at `https://www.bbc.co.uk/podcasts.json`, fetched once at resolver startup and re-fetched when the held copy is older than 24 hours. Each catalog entry SHALL carry the programme ID (`shortTitle`), canonical title, RSS feed URL, network ID, and last-publish date taken directly from the directory; the resolver SHALL NOT fetch per-entry RSS feeds to build the catalog. The catalog SHALL live in memory inside the resolver process and SHALL be the only source of **RSS-playable** Tier 1 candidates: membership of this catalog is the claim that a feed exists for the entry, so no other index may add entries to it. Titles the directory does not carry MAY still be matched by the separate `/programmes` A–Z index (see "A supplementary programmes index sourced from the /programmes A–Z player slice" in `content-resolution`), but a match there is NOT a Tier 1 candidate: it carries `source: "tier3"`, plays via brand→episode resolution rather than RSS, and is excluded from `tier1_count` and from the Tier 1 short-circuit.

#### Scenario: Directory is loaded at startup before the listener binds

- **WHEN** the resolver process starts
- **THEN** the resolver SHALL fetch the directory JSON (with a bounded timeout) and populate the in-memory catalog before the HTTP listener begins accepting traffic
- **AND** SHALL log the resulting entry count and the source used (`network`, `snapshot`, or `empty`)

#### Scenario: Successful fetch persists a snapshot

- **WHEN** a directory fetch succeeds
- **THEN** the resolver SHALL write the raw directory JSON to the configured snapshot path, best-effort
- **AND** a snapshot write failure SHALL log a warning and SHALL NOT affect the in-memory catalog

#### Scenario: Startup fetch failure falls back to the snapshot

- **WHEN** the startup directory fetch fails
- **AND** a previously persisted snapshot exists
- **THEN** the resolver SHALL populate the catalog from the snapshot
- **AND** the HTTP listener SHALL bind normally

#### Scenario: No network and no snapshot degrades to Tier 3, not failure

- **WHEN** the startup directory fetch fails
- **AND** no snapshot exists
- **THEN** the resolver SHALL log a single WARN and start with an empty catalog
- **AND** startup SHALL NOT fail on catalog grounds
- **AND** on-demand requests SHALL continue to resolve via the Tier 3 leg of the merged path

#### Scenario: Periodic refresh is daily and failure-tolerant

- **WHEN** the recurring refresh tick fires and the held directory copy is older than 24 hours
- **THEN** the resolver SHALL re-fetch the directory and replace the in-memory catalog on success
- **AND** a fetch failure SHALL preserve the existing in-memory catalog unchanged and retry on a later tick

#### Scenario: Malformed directory entries are skipped, not fatal

- **WHEN** a fetched directory contains entries missing a title or feed URL
- **THEN** the resolver SHALL exclude those entries from the catalog
- **AND** SHALL log the count of skipped entries
- **AND** SHALL load all well-formed entries normally

#### Scenario: The A–Z index does not enter the directory catalog

- **WHEN** the `/programmes` A–Z index is built and refreshed
- **THEN** no entry from it is added to the podcast directory catalog
- **AND** the directory catalog's entry count is unchanged by it

### Requirement: Podcast name resolution

The merged on-demand path's Tier 1 leg SHALL match the heard name against the canonical titles of all directory catalog entries, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold. When two entries' titles score equally, the entry with the most recent last-publish date SHALL win. When no entry reaches `HIGH_CONFIDENCE` by token overlap, a phonetic pass (Double Metaphone over precomputed title encodings) MAY contribute at most one additional candidate to the merged set; a phonetic-only match SHALL score below `HIGH_CONFIDENCE` and SHALL NOT short-circuit Tier 3. The catalog SHALL NOT carry alias lists. A canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^b[0-9a-z]{7}$`) at the call site.

#### Scenario: Heard name matches a directory title strongly enough to short-circuit

- **WHEN** the user utters "play more or less"
- **AND** the directory catalog holds an entry titled "More or Less"
- **THEN** `scoreTitle("more or less", "More or Less")` returns at least `HIGH_CONFIDENCE`
- **AND** the Tier 1 leg returns that entry as the candidate
- **AND** the merged path short-circuits Tier 3

#### Scenario: Duplicate titles tie-break on freshness

- **WHEN** the heard name scores equally against two catalog entries with the same title (e.g. the Radio 4 and World Service editions of "More or Less")
- **THEN** the Tier 1 leg SHALL return the entry with the most recent last-publish date

#### Scenario: Phonetic near-miss surfaces a candidate without short-circuiting

- **WHEN** the user's heard name (e.g. a misheard "moral less") scores below `HIGH_CONFIDENCE` against every catalog title by token overlap
- **AND** its Double Metaphone encoding matches a catalog title's encoding
- **THEN** the Tier 1 leg SHALL contribute that entry to the merged candidate set with a score below `HIGH_CONFIDENCE`
- **AND** the merged path SHALL NOT short-circuit Tier 3 on that candidate

#### Scenario: Heard name does not match any catalog title strongly enough

- **WHEN** the user utters a name that no catalog title scores against at or above `HIGH_CONFIDENCE` and no phonetic match exists
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a catalog entry to do so

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution

The resolver live integration test suite SHALL verify that a directory-listed brand resolves via the Tier 1 fast path within the unified `kind: "audio"` resolve contract.

#### Scenario: Play directory-listed brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "in our time" }` to `/play`
- **AND** "In Our Time" is present in the directory catalog
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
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

When the user utters the marker noun `podcast` adjacent to a target name (`the podcast <X>`, `<X> podcast`, `the <X> podcast`) or appends "on spotify" to a show name, routing SHALL be handled by the `spotify-playback` capability, not by this capability. The orchestrator SHALL NOT dispatch `play_audio` for such utterances, and the resolver's tier1 catalog SHALL NOT be consulted. This holds even when the named show happens to also exist in the tier1 directory catalog — the marker noun is treated as a behavioural signal (Spotify resume semantics) rather than a provider tag.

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
- **AND** the resolver's tier1 catalog SHALL NOT be consulted
- **AND** this capability SHALL NOT be involved in the response

