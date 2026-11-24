# live-radio

## Purpose
Resolve and play BBC live radio stations by name, using the simplest content tier available.
## Requirements
### Requirement: Play a live radio station by name
The orchestrator SHALL resolve a human-friendly station name to a playable stream and deliver it to the configured playback target (see the `playback` capability for target semantics and selection). For initial live playback with a UK-eligible egress, the resolved playable URL SHALL be BBC's master live HLS manifest URL (`hls/uk/.../aks` on Akamai) — the normal forward-only live HLS sliding window. When the egress is NOT UK-eligible the resolver SHALL instead return the international feed (`hls/nonuk/.../cfs`) so the station still plays; see the degraded-mode requirement below. A readiness probe that merely times out is not evidence that the egress is not UK-eligible: while the last positive UK answer is at most 10 minutes old and fewer than 3 consecutive probes have timed out, live radio SHALL stay on the UK feed (see the transient-timeout scenarios below). A positive non-UK answer, a probe failure other than a timeout, or the 3rd consecutive timeout still selects the international feed. The local manifest-shim URL (`http://127.0.0.1:<resolver-port>/live-shim/<station_id>.m3u8`) is used only when the user requests a rewind seek (see the rewind requirement below) and serves a VOD-shaped transformation of BBC's `.rewind.m3u8` variant so that mpv can deep-seek into BBC's broadcast history.

The rewind-capable variant SHALL be derived from the same feed the current session was resolved with, read back off the session's own URL rather than from a fresh readiness check (readiness can flip mid-session, and a session SHALL NOT mix the two feeds). For a UK-eligible session that is BBC's UK-rights HLS feed (`hls/uk/.../aks`, served by Akamai), so that rights-restricted UK content (Radio 1 chart shows, 5 Live cricket and football, F1 sessions, etc.) plays as broadcast rather than being silently substituted. For a degraded session — already playing the international Cloudfront WW feed (`hls/nonuk/.../cfs`) — the rewind variant SHALL be the WW one, so rewind works in degraded mode at the same accepted substitution cost as degraded live playback.

The session's feed SHALL be carried on the local shim URL as a `?feed=ww`
query for a degraded session and omitted entirely for a UK session, so that
every swap back to BBC's master URL — the explicit "back to live" action, the
proactive auto-swap and the watchdog EOF respawn — returns to that same feed,
and so that a UK session's URLs are unchanged.

#### Scenario: Play a station for live listening (happy path)
- **WHEN** the user runs `radiobox play radio4`
- **THEN** the orchestrator forwards the station name "radio4" to the resolver, which maps it to BBC ID `bbc_radio_fourfm`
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

#### Scenario: Tier 2 fails, no Tier 3 browser fallback
- **WHEN** the user runs `radiobox play radio4`
- **AND** Tier 2 resolution fails (network error, geo-block, or unexpected response from BBC's master m3u8 fetch or MediaSelector), outside the timeout-rule UK-to-WW retry described below
- **THEN** the resolver does NOT fall back to a Tier 3 browser path for live radio: Tier 3 is skipped with the reason `live_radio_no_tier3`
- **AND** the resolver returns `tier_exhausted` (HTTP 422) with the Tier 2 failure recorded in `tried`
- **AND** the orchestrator reports the play as failed rather than playing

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
- **AND** that UK feed was chosen on a positive UK answer, not on the transient-timeout rule below
- **THEN** segment fetches from mpv return 403 and the playback contract reports `error` rather than `playing`
- **AND** the failure mode is observable in resolver logs and in the playback state

Degraded mode narrows this window but cannot close it: the readiness probe and
the segment fetch are separate events, so a flip between them still produces the
loud 403 path. That path therefore remains specified, not removed.

#### Scenario: A transient readiness timeout after a recent good UK answer stays on the UK feed
- **WHEN** the readiness probe times out (`reason: "check_timeout"`)
- **AND** the last positive UK answer is at most 10 minutes old and fewer than 3 consecutive probes have timed out
- **THEN** Tier 2 SHALL return BBC's deterministic UK Akamai URL without calling MediaSelector, the station plays, and the `resolver.tier2` span carries `degraded: false` and `feed_basis: "timeout_recent_gb"`
- **AND** `/health` and the periodic readiness log line still report the probe's own answer (`connected: false`, `reason: "check_timeout"`), because operator alerts key off them
- **AND** when the cached readiness is stale and its last answer is already such a timeout, the live-radio play SHALL NOT wait on a fresh probe; it resolves UK at once and the probe refreshes in the background
- **AND** on the 3rd consecutive timeout, or once the last positive UK answer is older than 10 minutes, Tier 2 returns the WW URL with `degraded: true`

A timeout is a transient network failure, not a geo-block: on 2026-09-23 one
timeout during a Wi-Fi blip pinned a resumed Radio 4 session to the WW feed for
the rest of the session, because nothing moves a session back to UK.

#### Scenario: A UK play chosen on the timeout rule falls back to WW when it fails
- **WHEN** a live-radio `/play` resolved the UK feed on the transient-timeout rule (not on a positive UK answer)
- **AND** that UK stream fails to reach first-playing (403, mpv exit, or no `playback-time` advance) within a shortened 6 s first-playing window
- **THEN** the resolver SHALL re-resolve the same station on the WW feed and spawn it once, within the same `/play`
- **AND** that second `resolver.tier2` span carries `degraded: true` and `feed_basis: "uk_play_failed"`
- **AND** `/play` returns once the WW mpv has spawned, reporting its state then (typically `loading`), without waiting on WW first-playing; the spawn-to-playing timeout and the stall watchdog own the WW stream after that, and there is no further feed retry
- **AND** the replaced UK spawn's spawn-to-playing timeout SHALL NOT act on the WW spawn
- **AND** the resolver's own worst-case ceilings on this path (readiness probe, both spawns including their mpv IPC connect and property subscription, the UK first-playing window), zone setup excluded, SHALL sum to at most 22 s
- **AND** a UK play chosen on a positive UK answer that fails does NOT fall back (the loud-403 scenario above is unchanged)

#### Scenario: Unknown station name
- **WHEN** the user runs `radiobox play radio99`
- **AND** "radio99" does not match any known station mapping
- **THEN** the orchestrator returns an error listing available station names

#### Scenario: SOCKS proxy absence does not block live-radio resolution
- **WHEN** the user runs `radiobox play radio4`
- **AND** the SSH SOCKS tunnel is not running
- **THEN** the orchestrator still forwards the station name "radio4" to the resolver, which maps it to BBC ID `bbc_radio_fourfm`
- **AND** the resolver derives the live UK HLS manifest URL without requiring the SOCKS tunnel
- **AND** does not fail the live-radio command with a "SOCKS proxy not reachable" resolution error

#### Scenario: Removed laptop-local playback target is rejected
- **WHEN** the orchestrator is started with `RADIOBOX_PLAYBACK_TARGET` set to any value (for example `RADIOBOX_PLAYBACK_TARGET=local radiobox server`)
- **THEN** the orchestrator refuses to start with an error saying `RADIOBOX_PLAYBACK_TARGET` is no longer supported and all playback is delegated to the resolver
- **AND** no mpv is spawned on the dev host; live radio plays only through the resolver's `/play` on the resolver host
- **AND** the `radiobox play` client does not read the variable: it only talks to the orchestrator, so rewind on a dev host goes through the same resolver path as on the Pi (the live-shim URL swap)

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
Live radio has no Tier 3 browser fallback: a Tier 2 failure returns `tier_exhausted`. Where the Tier 3 browser is used for BBC content, the capability SHALL treat it as dependent on the browser runtime installed by `resolver/chromium/Containerfile` (Debian `chromium` at `/usr/bin/chromium`), whose BBC live HLS playback (AAC-LC + H.264 decode) has been validated end-to-end.

#### Scenario: Tier 3 fallback assumption is explicit
- **WHEN** the live-radio capability's relationship to the Tier 3 browser runtime is specified
- **THEN** the capability documentation states that live radio has no Tier 3 browser fallback (a Tier 2 failure returns `tier_exhausted`), and that where the browser is used, loading a BBC Sounds page behind the UK VPN is necessary but not sufficient — the runtime must also decode BBC HLS streams
- **AND** the supported runtime is Debian's `chromium` package, installed by `resolver/chromium/Containerfile` and launched as `/usr/bin/chromium`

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

- **WHEN** live-radio playback stalls and the watchdog has kept retrying for 10 minutes since the first stall of the episode without playback advancing
- **THEN** the resolver `/state` reports the `error` state with `error.message` containing `"playback_stalled_repeatedly"`
- **AND** the failure is observable to the orchestrator via the existing `/state` polling path (per the `playback` capability)
- **AND** the live-radio capability does NOT mask the failure as silent audio
- **AND** no spoken notice is given for the give-up

#### Scenario: A second stall shortly after a respawn is retried after a backoff, not surfaced as an error

- **WHEN** the watchdog has respawned mpv after a stall
- **AND** the respawned stream stalls again within 30 seconds (the network is still bad)
- **THEN** the watchdog respawns mpv again once the backoff since the previous respawn has elapsed, rather than transitioning to `error`
- **AND** while the stall persists, successive respawns are spaced at least 5 s, 10 s, 20 s, 30 s, then every 30 s after the previous respawn
- **AND** each respawn reuses the session's `ContentRef` (same URL and feed)

#### Scenario: Playing without any playback-time is a stall

- **WHEN** mpv has entered `playing` (initially or after a respawn) but reports no `playback-time` for 10 seconds
- **THEN** the watchdog treats it as a stall and it feeds the same backoff schedule
- **AND** `/state` does NOT report a silent `playing` indefinitely

#### Scenario: Retrying stops when the content is no longer wanted or playback recovers

- **WHEN** a stall episode is in progress
- **AND** playback advances again, or the user stops, or the user seeks (`/seek`), or a fresh `/play` replaces the content
- **THEN** the watchdog ends the episode: the next stall starts a fresh backoff with `consecutive` back at 1 and a fresh 10-minute ceiling
- **AND** a pending backoff respawn is cancelled and does not restart playback, except after a seek that reaches no stream, where it stays as the fresh episode's first attempt

#### Scenario: A pause suspends retrying without resetting the episode

- **WHEN** a stall episode is in progress
- **AND** the stream is paused (including the orchestrator's pause for the listen window on every wake)
- **THEN** the watchdog does not evaluate or respawn while paused
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept, not reset

#### Scenario: A fast-failing respawn feeds the backoff instead of ending playback

- **WHEN** a stall episode is in progress (at least one watchdog respawn already happened for this content)
- **AND** the respawned mpv exits, reaches end of stream / idle, fails to reach `playing` within the spawn timeout, or the respawn itself fails
- **AND** the 10-minute ceiling has not been reached
- **THEN** the resolver does NOT transition to `error` (`playback_exited`, `playback_failed_to_start`, `playback_respawn_failed`) or `stopped`
- **AND** `/state` reports `loading` while the next respawn waits for its backoff step
- **AND** at the ceiling it ends in `error` with `playback_stalled_repeatedly`
- **AND** with no stall episode in progress (e.g. a fresh `/play` that fails) those outcomes behave exactly as before

#### Scenario: A fresh play of the same station resets the retry ledger

- **WHEN** a stall episode on a station has recorded one or more respawns
- **AND** the user issues a new `/play` of the same station
- **THEN** the watchdog's respawn ledger is reset, so a subsequent stall respawns immediately with `consecutive` 1
- **AND** a voice "resume" (a `/pause` followed by a fresh `/play`) resets it the same way

### Requirement: Live-radio playback supports deep rewind into broadcast history

A live-radio session SHALL support seeking backward into BBC's broadcast history by up to the depth of the rewind manifest variant (typically ~6 hours), regardless of how long ago the user tuned in. The seek window SHALL NOT be bounded by the time the user has been listening; it SHALL be bounded only by what BBC's `.rewind.m3u8` variant lists.

When the user issues a rewind on a live-listening session (mpv currently on the master live HLS URL), the resolver SHALL kill mpv and restart it on the local `/live-shim/<station>.m3u8` URL with the seek target applied. The orchestrator SHALL cover the brief mpv kill-and-respawn gap with a Piper TTS confirmation (e.g. "restarting the programme"). Subsequent rewind operations within the same snapshot SHALL be pure mpv IPC seeks with no respawn.

This requirement enables the orchestrator's existing schedule-aware-rewind path ("restart the programme") to actually deliver the requested audio for any programme whose start is within the rewind window — replacing today's behaviour where the request fails with `rewind_out_of_buffer` even seconds after tune-in.

#### Scenario: Restart the programme after recent tune-in succeeds
- **WHEN** the user tunes in to Radio 4 at 17:30 (mpv playing BBC's master live URL)
- **AND** 30 seconds later issues "restart the programme"
- **AND** the current programme ("PM") started at 17:00
- **THEN** the orchestrator's schedule-aware-rewind computes Δ = 1830 seconds
- **AND** the orchestrator speaks "going back to the start of PM" via Piper TTS (the `playback` capability's restart confirmation template)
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
- **AND** mpv is on BBC's master live URL
- **THEN** the resolver restarts on the shim positioned at the snapshot's oldest point and answers ok with the distance actually rewound (`rewound_s` ≈ 6 h, per the `playback` capability)
- **AND** the orchestrator tells the listener it has gone back as far as it can (default: "I can't go back to the start of <title>, so I've gone back as far as I can"), and does NOT say "going back to the start of <title>"
- **AND** when mpv is already on the shim (the listener had rewound), the resolver's seek pre-check returns `seek_out_of_buffer` instead and the orchestrator returns the graceful-refusal envelope per the `skill-routing` capability ("can't rewind that far on live radio")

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
- **THEN** the orchestrator returns a graceful-refusal envelope ("nothing's playing", status `nothing_playing`) per the `skill-routing` capability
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

### Requirement: A paused live-radio session stays silent through stall recovery

While a session is paused (by the user, or by the orchestrator's pause for the listen window on every wake), stall recovery SHALL NOT start audible playback. That includes the case where a stall episode is in progress and a respawn is booked or owed. A `/pause` that arrives while a backoff respawn is booked SHALL take effect: `/pause` and `/state` report `paused`. A later `/unpause` SHALL resume the same content without a new `/play`. The stall episode's `consecutive` count and 10-minute ceiling SHALL be kept across the pause, as for a pause of a playing stream.

#### Scenario: A wake during a booked backoff respawn pauses it

- **WHEN** a stall episode is in progress and a backoff respawn is booked (`/state` reports `loading`)
- **AND** the resolver receives `/pause` (for example the orchestrator's listen-window pause on a wake)
- **THEN** `/pause` and `/state` report `paused`
- **AND** no audio starts while the session stays paused, including when the booked respawn's backoff step elapses
- **AND** a later `/unpause` resumes the same station without a new `/play`
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

#### Scenario: mpv exits or ends while paused inside a stall episode

- **WHEN** a stall episode is in progress
- **AND** the stream is paused
- **AND** mpv exits, goes idle, or reaches end of stream
- **THEN** no respawn starts audible playback while the session stays paused
- **AND** `/state` keeps reporting `paused`
- **AND** a later `/unpause` respawns and resumes the same content
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

### Requirement: A resolver-initiated mpv replacement is not a failed recovery attempt

When the resolver itself kills mpv in order to replace it (a zone switch, a live-shim swap, a rewind or back-to-live seek, or a watchdog respawn), the killed process's exit SHALL NOT count as a failed stall-recovery attempt. It SHALL NOT book a backoff respawn or advance the stall episode's `consecutive` count. Inside or outside a stall episode, `/state` SHALL NOT report `error` (`playback_exited`) for that exit while the replacement is being spawned. If the replacement fails before a new mpv is spawned, `/state` SHALL NOT keep reporting the killed stream: inside a stall episode the failure SHALL count as one more failed attempt, otherwise `/state` SHALL report `error`.

#### Scenario: A zone switch during a stall episode replaces mpv once

- **WHEN** a stall episode is in progress
- **AND** the user switches the content zone, so the resolver kills mpv and respawns it on the new zone
- **THEN** exactly one replacement mpv runs on the new zone
- **AND** no backoff respawn is booked by the killed mpv's exit
- **AND** the episode's `consecutive` count is not advanced by the switch

#### Scenario: A replacement outside a stall episode never reports an error

- **WHEN** no stall episode is in progress
- **AND** the resolver kills mpv to replace it (for example the user switches the content zone, or the watchdog respawns a stalled stream)
- **THEN** `/state` does not report `error` with `playback_exited` at any point between the kill and the new mpv's spawn
- **AND** `/state` reaches `loading` and then `playing` on the replacement

#### Scenario: A replacement that fails before its new mpv spawns does not keep reporting the killed stream

- **WHEN** the resolver kills mpv to replace it (for example the user switches the content zone, plays something new, or rewinds from live)
- **AND** the replacement fails before a new mpv is spawned (for example the BBC cookie jar cannot be read while the browser relaunches)
- **THEN** `/state` does not keep reporting the killed stream as `playing`
- **AND** inside a stall episode the failure counts as one more failed attempt, and the episode's next backoff respawn is booked
- **AND** outside a stall episode `/state` reports `error`

### Requirement: A newer mpv replacement supersedes an older one

The resolver SHALL replace mpv at most once for each cause. When another replacement (a `/seek` stream swap, or a zone switch) replaces mpv while a backoff respawn is booked, or after the watchdog has decided a stall respawn that has not run yet, the older respawn SHALL NOT replace the newer mpv. A booked respawn SHALL NOT absorb the newer mpv's exit as a duplicate of its own failed attempt: `/state` SHALL NOT keep reporting `playing` once the newer mpv has exited. A zone switch while the booked respawn's mpv has already exited SHALL leave that booked respawn as the one replacement, on the new zone. When the newer mpv has already exited by the time the older respawn runs, the older respawn SHALL still replace it, so playback recovers, unless the session was stopped meanwhile. A respawn that a newer replacement supersedes is not an attempt of the stall episode: it SHALL emit no `resolver.mpv.respawn` span, and the next respawn's `attrs.consecutive` SHALL be one higher than the last span emitted (1 when none was).

#### Scenario: A seek while a backoff respawn is booked supersedes the booking

- **WHEN** a stall episode is in progress and a backoff respawn is booked (`/state` reports `loading`)
- **AND** the user rewinds from live or asks for "back to live", and the resolver swaps streams for the `/seek`
- **THEN** the booked respawn does not replace the stream the seek started
- **AND** if that stream's mpv then exits, `/state` does not keep reporting `playing`

#### Scenario: A stall confirmed during a zone switch does not replace the rerouted stream

- **WHEN** the user switches the content zone while live-radio playback is frozen
- **AND** the watchdog confirms the stall while the switch is still in progress (for example while the living-room AirPlay session starts)
- **THEN** exactly one replacement mpv runs, on the new zone
- **AND** the watchdog's respawn does not kill it afterwards

#### Scenario: A zone switch while a backoff respawn is booked replaces mpv once

- **WHEN** a stall episode is in progress and a backoff respawn is booked
- **AND** the user switches the content zone
- **THEN** exactly one replacement mpv runs on the new zone: the zone switch's, or, when the old mpv has already exited, the booked respawn's
- **AND** no replacement kills a fresher one

#### Scenario: A rerouted stream that dies during the zone switch is still recovered

- **WHEN** the watchdog confirms a stall while a zone switch is still in progress
- **AND** the rerouted mpv exits before the switch finishes (for example it loses the audio-init race while the switch moves the Spotify streams)
- **THEN** the watchdog's respawn replaces the dead mpv, on the new zone
- **AND** `/state` ends `playing`, not `error`

#### Scenario: A superseded respawn is not counted

- **WHEN** a zone switch supersedes a stall respawn the watchdog has decided, or a backoff respawn that is booked
- **AND** the stream the zone switch started then stalls
- **THEN** the next `resolver.mpv.respawn` span's `attrs.consecutive` is one higher than the last span emitted, or 1 when none was

### Requirement: A stall episode survives the resolver's own stream swaps and ends at a user seek

A stream swap that the resolver makes on its own SHALL keep the open stall episode: its backoff step, its `consecutive` count and its 10-minute ceiling, measured from the episode's first stall. These swaps are the automatic shim → live swap near the snapshot edge and its end-of-stream retry. A flapping outage that crosses the shim ↔ master boundary SHALL therefore still back off and give up. A seek the user asks for through `/seek` ("back to live", a rewind, "restart the programme") SHALL end the open stall episode, as a fresh `/play` does, so the next stall starts a fresh backoff with `consecutive` back at 1 and a fresh 10-minute ceiling. A zone reroute is not a seek and SHALL keep the episode. A seek that swaps streams starts the fresh episode when it replaces mpv, whether or not it then answers `ok`. A `/seek` accepted while a backoff respawn is booked (or held by a pause) that does not swap streams reaches no playing stream, because the failed attempt's mpv is gone or at its end: it SHALL still start a fresh episode, and SHALL keep that respawn as the fresh episode's first attempt, run at once (at `/unpause` when held), so playback still recovers.

#### Scenario: The automatic swap back to live keeps the stall episode

- **WHEN** a stall episode is in progress on the shim URL after a rewind, with one or more respawns recorded
- **AND** the resolver swaps to BBC's master live URL on its own (the automatic swap near the snapshot edge, or its end-of-stream retry)
- **AND** the master stream then stalls
- **THEN** the next respawn continues the episode's `consecutive` count and waits the episode's next backoff step
- **AND** the give-up (`error` with `playback_stalled_repeatedly`) still comes 10 minutes after the episode's first stall, not 10 minutes after the swap

#### Scenario: A user seek starts a fresh stall episode

- **WHEN** a stall episode is in progress
- **AND** the user asks for "back to live" or a rewind, and the resolver accepts the `/seek`
- **AND** the stream stalls again afterwards
- **THEN** the watchdog respawns at once with `consecutive` 1
- **AND** the 10-minute ceiling is measured from this new stall

#### Scenario: A seek that reaches no stream leaves the booked respawn to recover

- **WHEN** a stall episode is in progress and a backoff respawn is booked because the respawned mpv exited or reached its end (`/state` reports `loading`, or `paused` when a `/pause` holds the respawn)
- **AND** the user seeks within the stream, and the resolver accepts the `/seek`
- **THEN** the booked respawn still runs, at once (at `/unpause` when held), and playback resumes
- **AND** its `resolver.mpv.respawn` span has `attrs.consecutive` 1, and the 10-minute ceiling is measured from the seek

### Requirement: A seek out of `error` starts a fresh stall episode

An `error` state SHALL NOT end the listening session: `/seek` SHALL still be accepted from `error`, and a seek that swaps streams SHALL respawn the same content. When a seek takes the session out of `error`, including after the 10-minute give-up (`playback_stalled_repeatedly`), the stall-episode ledger SHALL start fresh. A later stall SHALL then get the full backoff schedule and a fresh 10-minute ceiling, not an immediate give-up.

#### Scenario: Back to live after a give-up gets the full retry schedule again

- **WHEN** live-radio playback has given up after 10 minutes of stalls and `/state` reports `error` with `playback_stalled_repeatedly`
- **AND** the user asks for "back to live" or a rewind, and the seek respawns the station
- **AND** the stream later stalls again
- **THEN** the watchdog respawns with `consecutive` 1 rather than giving up at once
- **AND** later respawns follow the 5 s / 10 s / 20 s / 30 s backoff
- **AND** the next give-up comes only 10 minutes after this new first stall

#### Scenario: A rewind after a give-up starts fresh even when it fails

- **WHEN** `/state` reports `error` with `playback_stalled_repeatedly`
- **AND** the user asks for a rewind, and the resolver replaces the master stream with the shim, and either the shim starts but never reports a duration (the `/seek` still answers `ok: true`, reporting the requested distance) or the shim fails to spawn (the `/seek` answers `ok: false`)
- **THEN** a stall on the shim that did start gets `consecutive` 1 and the full backoff, not an immediate give-up
- **AND** a shim that fails to spawn leaves `/state` in `error` as a failed replacement, with no second `playback_stalled_repeatedly` give-up

