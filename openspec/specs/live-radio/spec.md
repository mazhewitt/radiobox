# live-radio

## Purpose
Resolve and play BBC live radio stations by name, using the simplest content tier available.

## Requirements

### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream.

#### Scenario: Play a station via Tier 2 API (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SOCKS proxy is available (SSH tunnel running)
- **THEN** the orchestrator resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** queries the MediaSelector API via the SOCKS proxy for an HLS stream URL
- **AND** starts playback of the stream in the VM

#### Scenario: Tier 2 fails, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play radio4`
- **AND** the Tier 2 API call fails (network error, geo-block, or unexpected response)
- **THEN** the orchestrator falls back to Tier 3
- **AND** calls the vm-service to navigate to `https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm`
- **AND** calls the vm-service to click the play button by ARIA role
- **AND** reports that playback started via browser fallback

#### Scenario: Unknown station name
- **WHEN** the user runs `radiobox play radio99`
- **AND** "radio99" does not match any known station mapping
- **THEN** the orchestrator returns an error listing available station names

#### Scenario: SOCKS proxy not available
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SSH SOCKS tunnel is not running
- **THEN** the Tier 2 attempt fails with a clear error message ("SOCKS proxy not reachable")
- **AND** the orchestrator falls back to Tier 3 (vm-service)

### Requirement: Station name resolution
The orchestrator SHALL map human-friendly names and aliases to BBC station identifiers.

#### Scenario: Multiple aliases for the same station
- **WHEN** the user runs `radiobox play r4` or `radiobox play "radio 4"` or `radiobox play radio4`
- **THEN** all resolve to BBC ID `bbc_radio_fourfm`

#### Scenario: Case-insensitive matching
- **WHEN** the user runs `radiobox play Radio4` or `radiobox play RADIO4`
- **THEN** the orchestrator matches case-insensitively
