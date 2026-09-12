## MODIFIED Requirements

### Requirement: Play a podcast by name

The orchestrator SHALL resolve any on-demand audio name (curated podcast or otherwise) to a playable episode via the unified `play_audio` tool. The curated catalog SHALL function as a Tier 1 fast-path optimisation, not a hard membership gate; names absent from the catalog SHALL still be resolvable via the merged Tier 1 + Tier 3 candidate path. For a Tier 1 resolution the orchestrator SHALL apply the heard-aware selection specified in the `episode-navigation` capability before playing: the newest episode plays when unheard, resumes when part-heard, and is offered an unheard alternative when already heard.

#### Scenario: Play latest episode of a curated podcast via Tier 1 RSS short-circuit

- **WHEN** the user runs `radiobox play audio in-our-time` (or utters "play in our time")
- **AND** the most recent episode has not been heard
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
