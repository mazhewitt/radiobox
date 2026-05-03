# podcasts

## Purpose
Resolve and play BBC podcasts by name, preferring RSS feeds (Tier 1) and falling back to browser automation (Tier 3).

## Requirements

### Requirement: Play a podcast by name
The orchestrator SHALL resolve a podcast name to a playable episode.

#### Scenario: Play latest episode via Tier 1 RSS (happy path)
- **WHEN** the user runs `radiobox play podcast in-our-time`
- **THEN** the orchestrator resolves "in-our-time" to programme ID `b006qykl`
- **AND** fetches the RSS feed from `https://podcasts.files.bbci.co.uk/b006qykl.rss`
- **AND** parses the feed to extract the most recent episode's audio URL
- **AND** starts playback of the audio in the VM

#### Scenario: Tier 1 RSS not available, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play podcast some-exclusive`
- **AND** the RSS feed returns 404 or has no enclosures (BBC Sounds exclusive)
- **THEN** the orchestrator falls back to Tier 3
- **AND** calls the resolver `/search` endpoint with the podcast name
- **AND** reports the search results or attempts to play the first match

#### Scenario: Unknown podcast name
- **WHEN** the user runs `radiobox play podcast unknown-show`
- **AND** "unknown-show" does not match any known podcast mapping
- **AND** the RSS URL for a guessed programme ID returns 404
- **THEN** the orchestrator falls back to Tier 3 search via resolver

### Requirement: Podcast name resolution
The orchestrator SHALL map known podcast names to BBC programme IDs.

#### Scenario: Known podcast with aliases
- **WHEN** the user runs `radiobox play podcast iot` or `radiobox play podcast in-our-time`
- **THEN** both resolve to programme ID `b006qykl`

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution
The resolver live integration test suite SHALL verify that known podcast names resolve through Tier 1 RSS and return correct programme IDs and playing state.

#### Scenario: Play known podcast via Tier 1 RSS
- **WHEN** the resolver live integration POSTs `{ kind: "podcast", name: "in our time" }` to `/play`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` or `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qykl`

#### Scenario: Play second known podcast via Tier 1 RSS
- **WHEN** the resolver live integration POSTs `{ kind: "podcast", name: "more or less" }` to `/play`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` or `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qshd`

#### Scenario: Unknown podcast name returns 404
- **WHEN** the resolver live integration POSTs `{ kind: "podcast", name: "nonexistent-podcast-12345" }` to `/play`
- **THEN** the responder SHALL return HTTP 404
- **AND** the error SHALL have `kind: "unknown_entity"`

### Requirement: Live resolver integration test for Tier 1→3 fallback
The resolver live integration test suite SHALL verify that when Tier 1 RSS resolves successfully, the fallback to Tier 3 browser search is not erroneously triggered.

#### Scenario: Tier 1 success does not attempt Tier 3
- **WHEN** a known podcast resolves successfully via Tier 1 RSS
- **THEN** the response SHALL NOT include `tried` entries for tier3
- **AND** the response SHALL indicate `source: "tier1"`

### Requirement: UTM e2e podcast fixture script
The UTM full e2e test stage SHALL include a fixture script that verifies podcast playback through the complete orchestrator pipeline.

#### Scenario: UTM fixture plays podcast via orchestrator /listen
- **WHEN** the UTM e2e fixture sends a pre-recorded WAV containing a podcast name to the orchestrator `/listen` endpoint
- **THEN** the orchestrator SHALL respond with `ok: true` and `tool: "play_podcast"`
- **AND** the result SHALL include the correct podcast_id or title matching the spoken podcast name
- **AND** the resolver SHALL transition to `state: "playing"` within the configured timeout

#### Scenario: UTM fixture stops podcast playback
- **WHEN** the UTM e2e fixture sends a pre-recorded stop WAV to the orchestrator `/listen` endpoint after podcast playback has started
- **THEN** the orchestrator SHALL respond with `ok: true` and `action: "stop"`
- **AND** the resolver SHALL transition to `state: "idle"` or `state: "stopped"` within the configured timeout
- **AND** no mpv process SHALL remain in the resolver container

#### Scenario: UTM fixture skips when WAV files are missing
- **WHEN** the required WAV fixture files are not present on the developer's laptop
- **THEN** the fixture script SHALL exit with code 0 and print a skip message
- **AND** SHALL NOT report a test failure
