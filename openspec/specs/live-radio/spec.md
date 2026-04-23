# live-radio

## Purpose
Resolve and play BBC live radio stations by name, using the simplest content tier available.
## Requirements
### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream and deliver it to the configured playback target (see the `playback` capability for target semantics and selection).

#### Scenario: Play a station via deterministic Tier 2 URL (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **THEN** the orchestrator resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** derives the BBC live DASH manifest URL for that station
- **AND** delegates playback of that URL to the configured playback target (default `VmMpv`; `LocalMpv` when `RADIOBOX_PLAYBACK_TARGET=local`)

#### Scenario: Tier 2 fails, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play radio4`
- **AND** the Tier 2 API call fails (network error, geo-block, or unexpected response)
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

### Requirement: Station name resolution
The orchestrator SHALL map human-friendly names and aliases to BBC station identifiers.

#### Scenario: Multiple aliases for the same station
- **WHEN** the user runs `radiobox play r4` or `radiobox play "radio 4"` or `radiobox play radio4`
- **THEN** all resolve to BBC ID `bbc_radio_fourfm`

#### Scenario: Case-insensitive matching
- **WHEN** the user runs `radiobox play Radio4` or `radiobox play RADIO4`
- **THEN** the orchestrator matches case-insensitively

### Requirement: Tier 3 browser fallback depends on a validated codec-capable runtime
The live-radio capability SHALL treat Tier 3 browser fallback as dependent on the VM browser runtime named in `deploy/vm/VM-REQUIREMENTS.md` (Debian `chromium` at `/usr/bin/chromium`), whose BBC live HLS playback (AAC-LC + H.264 decode) has been validated end-to-end.

#### Scenario: Tier 3 fallback assumption is explicit
- **WHEN** Phase 2 live-radio fallback behavior is specified
- **THEN** the capability documentation states that loading a BBC Sounds page behind the UK VPN is necessary but not sufficient — the runtime must also decode BBC HLS streams
- **AND** the supported runtime is named in `deploy/vm/VM-REQUIREMENTS.md` as Debian's `chromium` package (`/usr/bin/chromium`), with install steps

#### Scenario: Runtime validation is evidence-based
- **WHEN** the runtime is validated for Tier 3
- **THEN** navigating to a BBC Sounds live page and triggering the Play button results in the shadow-DOM media element reaching `readyState: 4` (HAVE_ENOUGH_DATA), `error: null`, and advancing `currentTime` — with a `blob:` MSE source attached
- **AND** the same navigation under a non-codec-capable runtime produces `readyState: 0`, `networkState: 3`, `error.code: 4` (MEDIA_ERR_SRC_NOT_SUPPORTED) with a populated UK HLS `currentSrc`

#### Scenario: Runtime validation informs follow-on playback work
- **WHEN** the browser-runtime spike produces a runtime decision
- **THEN** subsequent changes (`vm-browser-runtime-standardization`, `vm-service-playback-action-contract`, `tier3-playback-verification`) use that decision as their baseline assumption
- **AND** they do not need to re-scope the browser/codec question unless the runtime changes again

