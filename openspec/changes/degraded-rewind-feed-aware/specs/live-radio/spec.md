# live-radio

## MODIFIED Requirements

### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream and deliver it to the configured playback target (see the `playback` capability for target semantics and selection). For initial live playback with a UK-eligible egress, the resolved playable URL SHALL be BBC's master live HLS manifest URL (`hls/uk/.../aks` on Akamai) — the normal forward-only live HLS sliding window. When the egress is NOT UK-eligible the resolver SHALL instead return the international feed (`hls/nonuk/.../cfs`) so the station still plays; see the degraded-mode requirement below. The local manifest-shim URL (`http://127.0.0.1:<resolver-port>/live-shim/<station_id>.m3u8`) is used only when the user requests a rewind seek (see the rewind requirement below) and serves a VOD-shaped transformation of BBC's `.rewind.m3u8` variant so that mpv can deep-seek into BBC's broadcast history.

The rewind-capable variant SHALL be derived from the same feed the current session was resolved with, read back off the session's own URL rather than from a fresh readiness check (readiness can flip mid-session, and a session SHALL NOT mix the two feeds). For a UK-eligible session that is BBC's UK-rights HLS feed (`hls/uk/.../aks`, served by Akamai), so that rights-restricted UK content (Radio 1 chart shows, 5 Live cricket and football, F1 sessions, etc.) plays as broadcast rather than being silently substituted. For a degraded session — already playing the international Cloudfront WW feed (`hls/nonuk/.../cfs`) — the rewind variant SHALL be the WW one, so rewind works in degraded mode at the same accepted substitution cost as degraded live playback.

The session's feed SHALL be carried on the local shim URL as a `?feed=ww`
query for a degraded session and omitted entirely for a UK session, so that
every swap back to BBC's master URL — the explicit "back to live" action, the
proactive auto-swap and the watchdog EOF respawn — returns to that same feed,
and so that a UK session's URLs are unchanged.

#### Scenario: Play a station for live listening (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **THEN** the orchestrator resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** the resolver dispatches mpv to BBC's master live HLS URL (`https://a.files.bbci.co.uk/.../bbc_radio_fourfm.m3u8`) — the normal forward-only live HLS sliding window
- **AND** mpv plays the live stream forward without ever hitting end-of-file
- **AND** the playback state reports `state: "playing"` with no `duration` (or a small live-window duration)

#### Scenario: Rights-restricted UK content plays instead of being silenced
- **WHEN** the user runs `radiobox play radio1` during a chart show or other UK-rights-restricted slot
- **AND** the bbc-netns egress passes `X-Ip_is_uk_combined: "yes"` per BBC's userinfo endpoint
- **THEN** the audio delivered to the playback target carries the UK-broadcast content
- **AND** does not carry the international substitute or silence

#### Scenario: Station has no rewind variant — live still plays, rewind refuses gracefully
- **WHEN** the user runs `radiobox play <station>` for a station whose master m3u8 points at a variant URL without `.norewind.` in it, OR where the `.norewind` → `.rewind` swap returns a non-2xx
- **THEN** mpv plays the live stream forward-only via BBC's master URL (current behaviour)
- **AND** the shim endpoint serves the master m3u8 unchanged as a fallback when invoked for that station
- **AND** any subsequent rewind attempt for that station returns `seek_out_of_buffer` and the orchestrator's existing graceful-refusal path fires ("can't rewind that far on live radio")

#### Scenario: Tier 2 fails, fall back to Tier 3 browser
- **WHEN** the user runs `radiobox play radio4`
- **AND** Tier 2 resolution fails (network error, geo-block, or unexpected response from BBC's master m3u8 fetch)
- **THEN** the orchestrator falls back to Tier 3
- **AND** calls the resolver to navigate to `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm`
- **AND** calls the resolver `POST /playback/play` endpoint (not raw `/action` button clicking)
- **AND** reports playback started based on resolver playback contract state
- **AND** rewind support is not available on the Tier 3 path (browser-driven playback has its own seek semantics, out of scope for this requirement)

#### Scenario: UK-rights regression is detected and degrades rather than failing
- **WHEN** the bbc-netns egress regresses to `X-Ip_is_uk_combined: "no"` (Akamai re-flagged the VPN exit, dedicated IP rotated, etc.)
- **AND** the readiness probe observes this BEFORE resolution
- **THEN** Tier 2 SHALL return the WW URL, not the UK Akamai URL, and the station plays
- **AND** the turn is marked `degraded: true` on its `resolver.tier2` span

This supersedes the previous behaviour, which deliberately preferred a loud 403
over silent international substitution. That preference was correct while a
geo-block was assumed rare and brief; it proved wrong on 2026-08-06, when a
blacklisted exit took down all BBC audio for hours. The substitution risk is
unchanged and still real — it is now an accepted cost of staying on air rather
than a reason to fail.

#### Scenario: UK-rights regression that the probe misses still surfaces loudly
- **WHEN** readiness reports UK-eligible (for example its ~10 s cache is stale, or eligibility flips between the probe and the segment fetch)
- **AND** Tier 2 therefore returns the UK Akamai URL
- **THEN** segment fetches from mpv return 403 and the playback contract reports `error` rather than `playing`
- **AND** the failure mode is observable in resolver logs and in the playback state

Degraded mode narrows this window but cannot close it: the readiness probe and
the segment fetch are separate events, so a flip between them still produces the
loud 403 path. That path therefore remains specified, not removed.

#### Scenario: Unknown station name
- **WHEN** the user runs `radiobox play radio99`
- **AND** "radio99" does not match any known station mapping
- **THEN** the orchestrator returns an error listing available station names

#### Scenario: SOCKS proxy absence does not block live-radio resolution
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SSH SOCKS tunnel is not running
- **THEN** the orchestrator still resolves "radio4" to BBC ID `bbc_radio_fourfm`
- **AND** the resolver derives the live UK HLS manifest URL without requiring the SOCKS tunnel
- **AND** does not fail the live-radio command with a "SOCKS proxy not reachable" resolution error

#### Scenario: Laptop-local target plays the resolved stream on the dev host
- **WHEN** the user runs `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4`
- **AND** the resolver is reachable from the dev host on the configured port
- **THEN** the orchestrator spawns `mpv --no-video <bbc-live-url>` on the dev host
- **AND** the developer hears Radio 4 from the host's audio output
- **AND** the played audio is the UK-broadcast feed
- **AND** rewind operations work on the dev host the same way they do on the Pi (via the live-shim URL swap)

#### Scenario: Rewind works while the egress is not UK-eligible
- **WHEN** the user rewinds a live-radio session that was resolved on the international feed (`hls/nonuk/.../cfs`) because the egress is not UK-eligible
- **THEN** the shim fetches the master and the derived `.rewind.m3u8` variant from the WW base, not the UK base
- **AND** the rewind plays rather than failing with a 403
- **AND** a subsequent swap back to live (explicit, auto-swap, or watchdog EOF respawn) returns to the WW master URL, not the UK one

#### Scenario: A UK session never picks up the WW feed on rewind
- **WHEN** the user rewinds a live-radio session that was resolved on the UK feed (`hls/uk/.../aks`)
- **THEN** the shim URL carries no feed query and the rewind variant is derived from the UK base
- **AND** every swap back to master returns exactly BBC's UK master URL, so no silent international substitution can enter the healthy path
