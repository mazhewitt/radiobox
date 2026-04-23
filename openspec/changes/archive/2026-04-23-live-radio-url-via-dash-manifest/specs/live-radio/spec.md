## MODIFIED Requirements

### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream and deliver it to the configured playback target (see the `playback` capability for target semantics and selection).

#### Scenario: Play a station via deterministic Tier 2 URL (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **THEN** the orchestrator resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** derives the BBC live DASH manifest URL for that station
- **AND** delegates playback of that URL to the configured playback target (default `VmMpv`; `LocalMpv` when `RADIOBOX_PLAYBACK_TARGET=local`)

#### Scenario: Tier 2 fails, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play radio4`
- **AND** Tier 2 live-radio URL derivation fails (for example, the station is not in the deterministic live list or the URL pattern cannot be formed)
- **THEN** the orchestrator falls back to Tier 3
- **AND** calls the vm-service to navigate to `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm`
- **AND** calls the vm-service `POST /playback/play` endpoint (not raw `/action` button clicking)
- **AND** reports playback started based on vm-service playback contract state

#### Scenario: Unknown station name
- **WHEN** the user runs `radiobox play radio99`
- **AND** "radio99" does not match any known station mapping
- **THEN** the orchestrator returns an error listing available station names

#### Scenario: SOCKS proxy absence does not block live-radio resolution
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SSH SOCKS tunnel is not running
- **THEN** the orchestrator still resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** derives the live DASH manifest URL without requiring the SOCKS tunnel
- **AND** does not fail the live-radio command with a "SOCKS proxy not reachable" resolution error

#### Scenario: Laptop-local target plays the resolved stream on the dev host
- **WHEN** the user runs `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4`
- **AND** Tier 2 resolves successfully to a DASH manifest URL
- **THEN** the orchestrator spawns `mpv --no-video <url>` on the dev host (with `--http-proxy=$SOCKS_PROXY` if and only if a direct HEAD on the URL returns 403)
- **AND** the developer hears Radio 4 from the host's audio output