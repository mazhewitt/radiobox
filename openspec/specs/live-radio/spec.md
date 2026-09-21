# live-radio

## Purpose
Resolve and play BBC live radio stations by name, using the simplest content tier available.

## Requirements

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

### Requirement: Live-radio playback supports deep rewind into broadcast history

A live-radio session SHALL support seeking backward into BBC's broadcast history by up to the depth of the rewind manifest variant (typically ~6 hours), regardless of how long ago the user tuned in. The seek window SHALL NOT be bounded by the time the user has been listening; it SHALL be bounded only by what BBC's `.rewind.m3u8` variant lists.

When the user issues a rewind on a live-listening session (mpv currently on the master live HLS URL), the resolver SHALL kill mpv and restart it on the local `/live-shim/<station>.m3u8` URL with the seek target applied. The orchestrator SHALL cover the brief mpv kill-and-respawn gap with a Piper TTS confirmation (e.g. "restarting the programme"). Subsequent rewind operations within the same snapshot SHALL be pure mpv IPC seeks with no respawn.

This requirement enables the orchestrator's existing schedule-aware-rewind path ("restart the programme") to actually deliver the requested audio for any programme whose start is within the rewind window — replacing today's behaviour where the request fails with `rewind_out_of_buffer` even seconds after tune-in.

#### Scenario: Restart the programme after recent tune-in succeeds
- **WHEN** the user tunes in to Radio 4 at 17:30 (mpv playing BBC's master live URL)
- **AND** 30 seconds later issues "restart the programme"
- **AND** the current programme ("PM") started at 17:00
- **THEN** the orchestrator's schedule-aware-rewind computes Δ = 1830 seconds
- **AND** the orchestrator speaks "restarting the programme" via Piper TTS
- **AND** in parallel the resolver kills mpv, restarts on the shim URL, and seeks to the 17:00 position
- **AND** mpv plays forward from 17:00 in the shim's seekable-range (which spans ~6 h back)
- **AND** the user hears the TTS confirmation followed by the start of PM with no perceptible silence gap

#### Scenario: Subsequent rewind within the same shim session is a pure seek
- **WHEN** the user is already listening via the shim URL (a previous rewind landed them there)
- **AND** issues another rewind ("restart the programme" for an earlier programme)
- **THEN** the resolver issues an mpv IPC seek without killing/respawning mpv
- **AND** no TTS confirmation is required (no audible gap)

#### Scenario: Programme-restart at the edge of the rewind window
- **WHEN** the user issues "restart the programme" for a programme that started 5 h 50 min ago
- **AND** BBC's rewind manifest carries 6 h of segments
- **THEN** the seek succeeds and playback resumes from programme start

#### Scenario: Programme-restart beyond the rewind window
- **WHEN** the user issues "restart the programme" for a programme that started 7 h ago
- **AND** BBC's rewind manifest carries only ~6 h of segments
- **THEN** the resolver's seek pre-check (per the `playback` capability) returns `seek_out_of_buffer`
- **AND** the orchestrator returns the graceful-refusal envelope per the `skill-routing` capability ("can't rewind that far on live radio")

### Requirement: Live-radio playback supports returning to the live edge

A live-radio session that has been rewound (i.e. mpv is currently on the shim URL) SHALL support a "back to live" action that swaps mpv from the shim URL back to BBC's master live HLS URL, putting the user at the current wall-clock live edge — i.e. what is broadcasting right now. The orchestrator SHALL cover the brief mpv kill-and-respawn gap with a Piper TTS confirmation ("returning to live").

When mpv is already on the master live URL (the user was never rewound, or has already returned to live), "back to live" SHALL be a no-op success — the response confirms the user is already at live, and no respawn is performed.

#### Scenario: Back to live from a rewound position
- **WHEN** the user has rewound to the start of a programme that began 30 minutes ago (mpv on the shim URL)
- **AND** has listened for 5 minutes (so playback is 25 minutes behind wall-clock live)
- **AND** then issues "back to live"
- **THEN** the orchestrator speaks "returning to live" via Piper TTS
- **AND** in parallel the resolver kills mpv and restarts it on BBC's master live URL
- **AND** the user hears the TTS confirmation followed by current live audio with no perceptible silence gap

#### Scenario: Back to live when already on the master live URL is a no-op
- **WHEN** mpv is currently on BBC's master live URL (user has not rewound, or returned to live already)
- **AND** the user issues "back to live"
- **THEN** the resolver does NOT kill or respawn mpv
- **AND** the resolver returns success with a no-op indication
- **AND** the orchestrator speaks a short confirmation (e.g. "you're already live") OR omits the TTS — implementation choice

#### Scenario: Back to live with nothing playing returns refusal
- **WHEN** the resolver state is `idle` (no live-radio session active)
- **AND** the user issues "back to live"
- **THEN** the orchestrator returns a graceful-refusal envelope ("nothing to catch up to") per the `skill-routing` capability
- **AND** the resolver is not asked to swap or respawn anything

### Requirement: A rewound session that catches up to live auto-swaps back to the live URL

When mpv is playing through the shim URL (rewound) and forward playback approaches the snapshot's edge, the listener has effectively caught up to wall-clock live. The resolver SHALL auto-swap mpv from the shim URL to BBC's master live URL before mpv hits the snapshot's stale edge, so the session continues uninterrupted at live and does not silently terminate on EOF.

This auto-swap fires only while mpv is on the shim URL. Master-URL playback has BBC's natural live HLS sliding window and never hits EOF, so no proactive intervention is needed there.

#### Scenario: Listener who rewound and then listened all the way back to live edge
- **WHEN** the user is playing through the shim URL after a rewind
- **AND** `(duration - time-pos)` falls below the auto-swap threshold (default: 45 seconds)
- **THEN** the resolver kills mpv and restarts it on BBC's master live URL
- **AND** mpv plays forward from the current wall-clock live edge
- **AND** the user does NOT need to issue any voice command
- **AND** there is no Piper TTS confirmation (the swap is silent, since the user didn't request it)
- **AND** the audible gap covers only the mpv kill-and-respawn time

#### Scenario: Rewound listener mid-snapshot is not auto-swapped
- **WHEN** the user has rewound to a position well behind the snapshot's live edge (e.g. listening to a programme that started 30 minutes ago)
- **AND** the snapshot has ample forward headroom (`duration - time-pos > 45 seconds`)
- **THEN** the resolver does NOT auto-swap
- **AND** the user continues playing forward through the shim snapshot uninterrupted

#### Scenario: Auto-swap failure falls back to existing watchdog error path
- **WHEN** the resolver attempts an auto-swap from shim to master URL
- **AND** the master URL fetch fails (BBC unreachable, gluetun transient drop, etc.)
- **AND** the original shim snapshot then reaches EOF
- **THEN** the resolver retries the swap once
- **AND** if the retry also fails, the existing `playback_stalled_repeatedly` error path fires
- **AND** the failure is observable to the orchestrator via the existing `/state` polling path
