# podcasts

## Purpose
Resolve and play BBC podcasts by name, preferring RSS feeds (Tier 1) and falling back to browser automation (Tier 3).

## Requirements

### Requirement: Play a podcast by name

The orchestrator SHALL resolve any on-demand audio name (curated podcast or otherwise) to a playable episode via the unified `play_audio` tool. The curated catalog SHALL function as a Tier 1 fast-path optimisation, not a hard membership gate; names absent from the catalog SHALL still be resolvable via the merged Tier 1 + Tier 3 candidate path. For a Tier 1 resolution the orchestrator SHALL apply the heard-aware selection specified in the `episode-navigation` capability before playing: the newest episode plays when unheard, resumes when part-heard, and is offered an unheard alternative when already heard.

#### Scenario: Play latest episode of a curated podcast via Tier 1 RSS short-circuit

- **WHEN** the user runs `radiobox play audio in-our-time` (or utters "play in our time")
- **AND** the most recent episode has not been heard
- **THEN** the orchestrator routes to `play_audio` and the resolver's merged on-demand path
- **AND** the curated catalog produces a deterministic-clear Tier 1 candidate for `b006qykl`
- **AND** the resolver short-circuits Tier 3 and plays the most recent enclosure from `https://podcasts.files.bbci.co.uk/b006qykl.rss`
- **AND** the response does not wait on the Tier 3 (Chromium) search: the Tier 3 leg started concurrently is left to finish in the background, its result and any failure are discarded, and it contributes nothing to the response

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

The merged on-demand path's Tier 1 leg SHALL match the heard name against the canonical titles of all directory catalog entries, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold. When two entries' titles score equally, the entry with the most recent last-publish date SHALL win. When no entry reaches `HIGH_CONFIDENCE` by token overlap, a phonetic pass (Double Metaphone over precomputed title encodings) MAY contribute at most one additional candidate to the merged set; a phonetic-only match SHALL score below `HIGH_CONFIDENCE`, SHALL NOT short-circuit Tier 3, and SHALL be marked `phonetic: true` on the emitted candidate. The catalog SHALL NOT carry alias lists. A canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^[bmp][0-9a-z]{7}$`) at the call site — BBC PIDs are issued with `b`, `m` and `p` prefixes (`b006qskw` = PM, `m002bl0x` a TV episode, `p002vsmz` = BBC News), and the earlier `b`-only regex rejected the other two outright.

Every candidate this leg contributes SHALL carry the `phonetic` flag explicitly — `true` for the phonetic pass's contribution, `false` for a token match and for a raw-PID passthrough — never absent. Absent and `false` are different things over the wire, and a consumer that has to guess which one it is received cannot enforce anything. Marking the candidate is a required behaviour of this leg and not merely a convenience for the orchestrator: design D6 of `2026-07-07-catalog-from-podcast-directory` promised that a sound-alike would never auto-play, that promise was enforceable only downstream, and for a month nothing enforced it because the produced candidate was indistinguishable from a token match. Scoring the candidate below `HIGH_CONFIDENCE` stops it short-circuiting the resolver; it does not stop it being played. The flag is what makes the guarantee reach the play decision.

A phonetic candidate's **emitted** score SHALL be capped at a stated constant that sits above every shipped `MIN_PLAUSIBLE` default and below every shipped `HIGH_CONFIDENCE` default, rather than being whatever the token scorer happens to produce for a title the heard words never matched. This states the "scores below `HIGH_CONFIDENCE`" requirement above by construction at the producer instead of as a consequence of the scorer's arithmetic, alongside the existing single-token cap that closes the same shape of loophole. The cap SHALL only ever lower a score, and SHALL NOT put the candidate below `MIN_PLAUSIBLE`: a sound-alike must remain rankable, offerable in a clarification and playable once confirmed — it must only stop being auto-playable.

The cap alone SHALL NOT be relied on as the whole of that guarantee, and the reason is worth stating rather than leaving implicit: no emitted number is robust against a consumer whose threshold is configured below it, and `RADIOBOX_RESOLVER_HIGH_CONFIDENCE` and `RADIOBOX_RANK_HIGH_CONFIDENCE` are independently configured on different hosts. The configuration-independent half of the guarantee lives with the consumer — see `content-resolution`'s "The fast path never opens a window".

#### Scenario: A phonetic candidate's emitted score is capped

- **WHEN** a phonetic pass contributes a candidate whose raw token score against the heard query is above the cap
- **THEN** the emitted `score` is the cap, not the raw score
- **AND** the cap governs the merged ordering too, so the sound-alike cannot outrank a token match scoring between the cap and its raw score
- **AND** the emitted score is still at or above `MIN_PLAUSIBLE`, so the candidate can still be offered for confirmation
- **WHEN** the phonetic candidate's raw token score is already below the cap
- **THEN** its own lower score is emitted unchanged

A PID that is present in the directory catalog SHALL resolve to that catalog entry as a Tier 1 candidate. A PID that is NOT in the catalog SHALL be contributed as a Tier 3 brand candidate (`/sounds/brand/<pid>`), NOT as Tier 1: `source: 'tier1'` asserts that a public RSS feed exists, the Tier 1 cascade has no tier fallback by design, and Sounds-only brands (BBC News, PM, Today) have no feed — claiming Tier 1 for them turns a playable programme into a failed turn.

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

#### Scenario: A phonetic contribution is distinguishable from a token match

- **WHEN** the Tier 1 leg contributes both a below-threshold token match and a phonetic assist for the same query
- **THEN** the phonetic assist carries `phonetic: true` and the token match carries `phonetic: false`
- **AND** both fields are present on the emitted candidates rather than absent

#### Scenario: Heard name does not match any catalog title strongly enough

- **WHEN** the user utters a name that no catalog title scores against at or above `HIGH_CONFIDENCE` and no phonetic match exists
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a catalog entry to do so

#### Scenario: A b-, m- or p-prefixed PID is recognised

- **WHEN** the `name` argument is `b006qskw`, `m002bl0x` or `p002vsmz`
- **THEN** the call site detects it as a programme ID rather than scoring it as a title

#### Scenario: A PID absent from the catalog resolves via the brand path, not RSS

- **WHEN** the `name` argument is a PID with no directory catalog entry (e.g. `p002vsmz`, the BBC News brand, which has no podcast feed)
- **THEN** the candidate carries `source: 'tier3'` with href `/sounds/brand/<pid>`
- **AND** resolution does NOT enter the Tier 1 RSS path, which would fail with no fallback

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
