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
- **AND** calls the vm-service `/search` endpoint with the podcast name
- **AND** reports the search results or attempts to play the first match

#### Scenario: Unknown podcast name
- **WHEN** the user runs `radiobox play podcast unknown-show`
- **AND** "unknown-show" does not match any known podcast mapping
- **AND** the RSS URL for a guessed programme ID returns 404
- **THEN** the orchestrator falls back to Tier 3 search via vm-service

### Requirement: Podcast name resolution
The orchestrator SHALL map known podcast names to BBC programme IDs.

#### Scenario: Known podcast with aliases
- **WHEN** the user runs `radiobox play podcast iot` or `radiobox play podcast in-our-time`
- **THEN** both resolve to programme ID `b006qykl`
