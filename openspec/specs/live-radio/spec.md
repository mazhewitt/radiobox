# live-radio

## Purpose
Resolve and play BBC live radio stations by name, using the simplest content tier available.
## Requirements
### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream and deliver it to the configured playback target (see the `playback` capability for target semantics and selection). The resolved Tier 2 stream URL SHALL target BBC's UK-rights HLS feed (`hls/uk/.../aks`, served by Akamai), not the international Cloudfront WW feed (`hls/nonuk/.../cfs`), so that rights-restricted UK content (Radio 1 chart shows, 5 Live cricket and football, F1 sessions, etc.) plays as broadcast rather than being silently substituted.

#### Scenario: Play a station via deterministic Tier 2 URL (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **THEN** the orchestrator resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** the resolver returns a Tier 2 stream URL whose path matches `hls/uk/.+/aks/bbc_radio_fourfm\.m3u8`
- **AND** delegates playback of that URL to the configured playback target (default `VmMpv`; `LocalMpv` when `RADIOBOX_PLAYBACK_TARGET=local`)

#### Scenario: Rights-restricted UK content plays instead of being silenced
- **WHEN** the user runs `radiobox play radio1` during a chart show or other UK-rights-restricted slot
- **AND** the bbc-netns egress passes `X-Ip_is_uk_combined: "yes"` per BBC's userinfo endpoint
- **THEN** the audio delivered to the playback target carries the UK-broadcast content
- **AND** does not carry the international substitute or silence

#### Scenario: Tier 2 fails, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play radio4`
- **AND** the Tier 2 API call fails (network error, geo-block, or unexpected response)
- **THEN** the orchestrator falls back to Tier 3
- **AND** calls the resolver to navigate to `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm`
- **AND** calls the resolver `POST /playback/play` endpoint (not raw `/action` button clicking)
- **AND** reports playback started based on resolver playback contract state

#### Scenario: UK-rights regression surfaces loudly
- **WHEN** the bbc-netns egress regresses to `X-Ip_is_uk_combined: "no"` (Akamai re-flagged the VPN exit, dedicated IP rotated, etc.)
- **AND** Tier 2 returns the UK Akamai URL
- **THEN** mpv segment fetches return 403 and the playback contract reports `error` rather than `playing`
- **AND** the failure mode is observable in resolver logs and in the playback state, not silently masked by international-catalog substitution

#### Scenario: Unknown station name
- **WHEN** the user runs `radiobox play radio99`
- **AND** "radio99" does not match any known station mapping
- **THEN** the orchestrator returns an error listing available station names

#### Scenario: SOCKS proxy absence does not block live-radio resolution
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SSH SOCKS tunnel is not running
- **THEN** the orchestrator still resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** derives the live UK HLS manifest URL without requiring the SOCKS tunnel
- **AND** does not fail the live-radio command with a "SOCKS proxy not reachable" resolution error

#### Scenario: Laptop-local target plays the resolved stream on the dev host
- **WHEN** the user runs `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4`
- **AND** Tier 2 resolves successfully to a UK HLS manifest URL
- **THEN** the orchestrator spawns `mpv --no-video <url>` on the dev host (with `--http-proxy=$SOCKS_PROXY` if and only if a direct HEAD on the URL returns 403)
- **AND** the developer hears Radio 4 from the host's audio output
- **AND** the played audio is the UK-broadcast feed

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
- **THEN** subsequent changes (`vm-browser-runtime-standardization`, `resolver-playback-action-contract`, `tier3-playback-verification`) use that decision as their baseline assumption
- **AND** they do not need to re-scope the browser/codec question unless the runtime changes again

### Requirement: Live-radio playback recovers from mid-stream stalls without user intervention

A live-radio session that has reached `state: "playing"` SHALL recover from a mid-stream playback stall (defined in the `playback` capability as `playback-time` failing to advance for `RADIOBOX_PLAYBACK_STALL_MS` while `pause` is `false`) without requiring a wake-word retry or any other user-issued voice command. The recovery SHALL produce at most a brief audible gap covering the kill-and-respawn time; the live-radio capability SHALL NOT silently terminate audio output for periods longer than that gap when the underlying CDN and VPN remain healthy.

#### Scenario: Stalled Radio 4 stream resumes audibly after watchdog respawn

- **WHEN** `radiobox play radio4` has reached `state: "playing"` and is producing audio
- **AND** mpv subsequently stalls (e.g. due to Akamai keep-alive closures accumulating CLOSE-WAIT sockets, as observed 2026-05-09)
- **AND** the underlying gluetun VPN tunnel and BBC CDN remain reachable
- **THEN** the resolver's playback watchdog respawns mpv on the same UK HLS manifest URL
- **AND** audio resumes from the live edge of the stream within seconds
- **AND** the user does NOT need to issue a wake-word command to recover

#### Scenario: Repeated stalls surface as a playback error rather than silence

- **WHEN** live-radio playback stalls and the watchdog respawn rate-limit (one per 30 seconds per URL) is exceeded
- **THEN** the resolver `/state` reports the `error` state with `error.message` containing `"playback_stalled_repeatedly"`
- **AND** the failure is observable to the orchestrator via the existing `/state` polling path (per the `playback` capability)
- **AND** the live-radio capability does NOT mask the failure as silent audio

