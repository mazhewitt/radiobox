# audio-duck-on-wake Specification

## Purpose
Defines the audio ducking behavior when wake-word detection triggers, including pausing playback before capture and automatically unpausing after voice processing completes.
## Requirements
### Requirement: Wake-word detection triggers audio pause before utterance capture

When the wake-word service detects a wake word above the configured confidence threshold, the service SHALL always POST `/listening/start` to the orchestrator (in `alsa` mode only), regardless of the resolver state. The orchestrator SHALL apply the duck mediation appropriate to the current playback state:

- **A timer chime is currently firing**: attenuate the chime sink by approximately 20 dB for the duration of the wake-driven listening window, and return `{paused: false, chime_ducked: true}` to the satellite. The chime SHALL continue playing at the attenuated level so the user can still hear it; the attenuation makes the user's barge-in command audible to the mic. The orchestrator SHALL restore the chime's original level after `/listen` resolves, in the same way music playback is unpaused, UNLESS the resolved command silenced the chime via the chime context override. **Backend caveat**: on hardware where the chime backend is `aplay` or `pw-play` (no live volume control — neither can seek or scale a playing stream), the "attenuate" SHALL degrade to a graceful silence-during-listen: the satellite SHALL stop the in-flight chime when ducking is requested, and SHALL NOT restart it on restore (aplay can only restart from the beginning, which is worse UX than letting the chime end early). On hardware where the backend is `sounddevice` (PortAudio with a writable PCM buffer — e.g. the Pi's `plug_C50_chime`), full live attenuation works and the chime continues playing at the reduced level. Both branches return `chime_ducked:true` and execute the restore-or-silence-aware unpause path; the difference is purely the audible chime envelope during the listen window.
- **`current_provider == Spotify`**: pause the Spotify Connect stream via `PUT /v1/me/player/pause` on the named librespot device: the request carries the device id the last successful `play_spotify` started playback on, so a session since moved to another device is left alone. With no id remembered (Spotify started from the app, or the orchestrator restarted) the request carries none; no device lookup is added to the wake path. The orchestrator SHALL NOT issue `resolve::pause` on this branch — the resolver / mpv only owns BBC content, so calling it would be a wasted round trip while the Spotify stream kept playing over the user's voice. The response SHALL be `{paused: <bool>, source: "spotify"}`, where `paused` is `true` when the Spotify API accepted the pause and `false` when the pause attempt failed (degraded client, no active device, network error). A failed Spotify pause SHALL NOT fail `/listening/start` — the listen window still opens; the satellite captures the user's command as best it can over the residual audio. A BBC stream that is also playing in this state (Spotify was started from a phone while BBC played, and librespot's `playing` event made Spotify the provider) is left playing through the capture: only Spotify is paused and only Spotify is resumed. This is intended (Maz, 2026-11-27).
- **`current_provider == Bbc` and resolver playing media** (live radio, podcast, programme): pause mpv via IPC and return `{paused: true}` to the satellite. The pause SHALL preserve playback position (for podcasts) or accept HLS edge-skip on resume (for live radio).
- **`current_provider == Bbc` and resolver idle or stopped**: return `{paused: false}` — pause is a no-op.
- **`current_provider == Bbc` and Spotify also playing on the Radiobox** (librespot's last player event was `playing`, e.g. Spotify was started from a phone while a BBC stream played and BBC then became the provider): pause BOTH — the resolver pause above AND the Spotify pause aimed at the remembered device, as on the Spotify branch. The two pauses SHALL be issued concurrently, so the capture starts no later than the slower of the two. The response is the BBC shape with `paused: true` when either pause took effect, plus `spotify_paused: <bool>`. A failed Spotify pause is logged at WARN and does not fail `/listening/start`. With librespot not playing, or when the window owes no resume (`PlaybackIntent` was not `Playing` at the wake, e.g. after a user stop or after the auto-resume gave up on a dead session), no Spotify request is made on this branch.

The orchestrator SHALL record, for the listen window, which sources its wake pause was issued to (BBC, Spotify, both, or neither); end-of-listen resumes exactly those (see "Audio automatically unpauses…" below).

When `current_provider == Spotify` and a chime is also firing, the chime-ducking branch takes precedence (chimes are short and typically need acknowledgement); the Spotify pause SHALL NOT fire on that branch. The unpause path that runs after `/listen` resolves correctly resumes Spotify via the same provider check (see "Audio automatically unpauses…" below).

The single-dependency invariant on the satellite (only depends on orchestrator) is preserved.

#### Scenario: Wake detection pauses active playback before capture

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** audio is currently playing (resolver state is `playing`)
- **THEN** the satellite POSTs to the orchestrator's `/listening/start` endpoint with a default 500 ms timeout
- **AND** the orchestrator forwards a pause request to the resolver
- **AND** the resolver pauses mpv playback via IPC
- **AND** the orchestrator returns `{paused: true}` to the satellite
- **AND** the satellite opens the VAD-endpointed capture immediately after receiving the response

#### Scenario: Wake detection when nothing is playing returns paused:false

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** no audio is playing (resolver state is `idle` or `stopped`)
- **AND** no chime is currently firing
- **THEN** the satellite still POSTs to `/listening/start`
- **AND** the orchestrator returns `{paused: false}` (the resolver's pause is a no-op on idle)
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Wake detection during a firing chime ducks the chime (sounddevice backend)

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** a timer chime is currently playing on the satellite's sounddevice backend (e.g. `plug_C50_chime` on Pi)
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator instructs the satellite to attenuate the chime by approximately 20 dB
- **AND** the satellite stops the in-flight sd.play and replays the same PCM scaled down by the requested dB
- **AND** the orchestrator returns `{paused: false, chime_ducked: true}` to the satellite
- **AND** the chime continues playing at the attenuated level through the capture window
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Wake detection during a firing chime silences the chime (aplay backend)

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** a timer chime is currently playing on the satellite's aplay backend (e.g. UTM dev mirror, where sounddevice fails to open the chime device)
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator instructs the satellite to attenuate the chime
- **AND** the satellite (lacking live volume control on aplay) silences the chime via the existing `/chime/stop` mechanism instead
- **AND** the orchestrator returns `{paused: false, chime_ducked: true}` to the satellite (the differentiated response shape is preserved regardless of backend)
- **AND** the satellite opens the VAD-endpointed capture immediately
- **AND** the post-listen restore path detects the chime is no longer active (silenced, not paused) and is a no-op for the restore — the chime does NOT restart from the beginning

#### Scenario: Chime attenuation is restored after the listening window completes

- **WHEN** a wake-driven listening window has ducked an in-flight chime on the satellite's sounddevice backend
- **AND** the orchestrator's `/listen` pipeline resolves
- **AND** the resolved command is NOT a chime-silencing command
- **THEN** the orchestrator asks the satellite to restore the chime sink to its pre-duck level
- **AND** the satellite stops the attenuated playback and replays the chime PCM at full volume, so the chime plays audibly until its natural end
- **AND** on the aplay or pw-play backend (pw-play is the only backend under PipeWire), where the duck already silenced the chime, the restore is a no-op and the chime does NOT restart

#### Scenario: Wake detection while Spotify is playing pauses via the Spotify Web API

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** `current_provider == Spotify` (a successful `play_spotify` set this earlier)
- **AND** no chime is currently firing
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator calls `PUT /v1/me/player/pause` on the named "Radiobox" Spotify Connect device
- **AND** the orchestrator does NOT call the resolver's `/pause` endpoint (the resolver only owns BBC content)
- **AND** the orchestrator returns `{paused: true, source: "spotify"}` to the satellite
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Spotify pause failure does not fail /listening/start

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** `current_provider == Spotify`
- **AND** the Spotify pause attempt fails (degraded client, no active device, transport error)
- **THEN** the orchestrator logs the failure at WARN level
- **AND** the orchestrator returns `{paused: false, source: "spotify"}` to the satellite with HTTP 200
- **AND** the satellite opens the VAD-endpointed capture immediately (the wake window does not block on Spotify health)

#### Scenario: Wake while BBC and Spotify both play pauses and resumes both

- **WHEN** Spotify was started on the Radiobox while a BBC stream played, and BBC is the current provider
- **AND** librespot's last player event was `playing`
- **AND** OpenWakeWord reports a detection above threshold
- **THEN** the orchestrator issues one resolver `/pause` and one Spotify `PUT /v1/me/player/pause` aimed at the Radiobox device, concurrently
- **AND** the satellite opens the capture
- **AND** when the listen window ends without a stop, the orchestrator issues one resolver `/unpause` and one Spotify `PUT /v1/me/player/play`
- **AND** `PlaybackIntent` transitions to `Playing`

#### Scenario: Wake while only BBC plays makes no Spotify request

- **WHEN** BBC is the current provider
- **AND** librespot's last player event was not `playing`
- **AND** OpenWakeWord reports a detection above threshold
- **THEN** the orchestrator pauses through the resolver only and returns `{paused: true}` with no `source`
- **AND** the window's end resumes through the resolver only
- **AND** no Spotify Web API request is made during the window

#### Scenario: A user stop during a two-source window resumes neither

- **WHEN** a wake paused both a BBC stream and Spotify
- **AND** the user says "stop everything" (or another stop) inside the window
- **THEN** the window's end resumes neither source
- **AND** `PlaybackIntent` stays `UserStopped`

#### Scenario: Pause preserves podcast playback position

- **WHEN** a podcast is playing (Tier 1 RSS)
- **AND** wake detection triggers pause
- **THEN** mpv pauses at the current playback position
- **AND** the position is preserved for a subsequent unpause

#### Scenario: Live-radio pause-and-unpause survives a long voice pipeline

- **WHEN** live radio is playing (Tier 2 HLS, e.g. BBC Radio 4)
- **AND** wake detection triggers pause via `/listening/start`
- **AND** the full voice pipeline (capture + STT + LLM + execute + TTS) takes 8–12 s wall-clock
- **AND** the resolved command is NOT in the no-unpause guard set
- **THEN** the orchestrator's implicit unpause attempts `resolve::unpause()` after the pipeline completes
- **AND** mpv either resumes from the paused position or skips to the live edge if HLS segments have rotated
- **AND** the user-perceived outcome is "audio comes back" rather than a permanent silence
- **AND** if mpv cannot resume at all, the failure is logged and audio remains stopped (user can recover with a voice command)

### Requirement: Audio automatically unpauses after voice pipeline completes

The orchestrator SHALL track playback intent across user turns via an in-memory `PlaybackIntent` state with four states: `Idle` (no provider has played in this session), `Playing` (a provider is actively playing), `ListenDucked` (a `/listening/start` paused a previously-playing provider and a resume is owed at end-of-listen), and `UserStopped` (the user explicitly stopped or paused playback and no automatic resume is permitted until the user issues a new play / resume command).

Transitions are driven by:

- **`/listening/start` handling**: when the prior state is `Playing`, transitions to `ListenDucked` AND records the prior provider; when the prior state is `Idle` or `UserStopped`, the state is unchanged and the duck call is omitted or a no-op (Spotify pause on an already-paused session is still permitted but does not change orchestrator state).
- **Skill dispatch outcomes**: a successful `play_audio`, `play_live_radio`, `play_spotify`, or `playback_control` Resume transitions to `Playing` (and clears `UserStopped` if set); a successful `playback_control` Stop or Pause, or `stop_everything`, transitions to `UserStopped`.
- **End-of-listen** (defined below): when state is `ListenDucked`, resumes audio via the provider-appropriate API and transitions to `Playing`; for any other state, end-of-listen is a no-op.

End-of-listen is triggered exactly once per `/listening/start` by whichever of the following arrives first: (a) `/listen` completion (success or error path), (b) `/listening/cancel` from the satellite, or (c) the orchestrator's listen watchdog firing. The listen watchdog fires only after `RADIOBOX_LISTEN_WATCHDOG_MS` with **no sign of life**: a `/listen` turn under the same listen token that is still resolving, or a live follow-up window opened under that token, defers the watchdog until that turn resolves or that window's deadline passes (plus a short grace so the satellite's own `/listening/cancel` normally lands first) — the watchdog measures abandonment from the last sign of life, not from `/listening/start`, so a slow turn's own LLM and TTS time is never counted against the follow-up window it opens. The resume SHALL cover exactly the sources the window's wake pause was issued to: Spotify via `PUT /v1/me/player/play` (no body), BBC via the resolver's `/unpause` endpoint, both concurrently when the wake paused both, and neither when it paused neither. A superseding wake that inherits the owed resume also inherits what the earlier wake paused. When no record exists (the window ended before `/listening/start` recorded it, or the content plays in the living room and was not paused), the resume branches on the current `current_provider`: when `Spotify`, resume via `PUT /v1/me/player/play`; when `Bbc`, call the resolver's `/unpause`. Resume failures SHALL be logged at WARN and SHALL NOT change the `/listen` response.

The orchestrator SHALL NOT make resume decisions based on a per-skill `should_unpause_after` flag — resume policy is entirely determined by `PlaybackIntent` state at end-of-listen.

#### Scenario: Unpause after non-playback-control commands

- **WHEN** the voice pipeline resolves to a `NowPlaying`, weather query, shopping-list add, or volume-change command
- **AND** `PlaybackIntent` was `ListenDucked` when `/listen` completed
- **THEN** the orchestrator runs end-of-listen and resumes via the provider-appropriate API
- **AND** transitions `PlaybackIntent` to `Playing`
- **AND** audio comes back from the paused position (or live edge, for stale HLS)

#### Scenario: No unpause after explicit Stop command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Stop`
- **AND** `PlaybackIntent` was `ListenDucked` when the Stop dispatched
- **THEN** the Stop dispatch transitions `PlaybackIntent` to `UserStopped`
- **AND** end-of-listen sees `UserStopped` and does NOT resume
- **AND** playback remains stopped as the user intended

#### Scenario: No unpause after explicit Pause command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Pause`
- **AND** `PlaybackIntent` was `ListenDucked` when the Pause dispatched
- **THEN** the Pause dispatch transitions `PlaybackIntent` to `UserStopped`
- **AND** end-of-listen does NOT issue an additional resume
- **AND** playback remains paused as the user intended

#### Scenario: No unpause after new Play command replaces content

- **WHEN** the voice pipeline resolves to a `LiveStation`, `Podcast`, `Programme`, `play_spotify`, or `PlaybackAction::Resume` command
- **AND** `PlaybackIntent` was `ListenDucked` when the play dispatched
- **THEN** the play dispatch transitions `PlaybackIntent` to `Playing`
- **AND** end-of-listen sees `Playing` and does NOT issue an additional resume
- **AND** the new playback starts via the normal `/play` path

#### Scenario: No unpause after user stopped, then asked a question

- **WHEN** the user says "Jarvis, stop" while audio is playing
- **AND** `PlaybackIntent` transitions to `UserStopped`
- **AND** on a subsequent turn the user says "what's the weather"
- **AND** `/listening/start` sends its usual pause, which changes nothing because nothing is playing (the resolver's `/pause` for BBC, the Web API pause for Spotify), and leaves `PlaybackIntent` at `UserStopped`
- **AND** the weather skill returns its forecast
- **THEN** end-of-listen sees `UserStopped` and does NOT resume
- **AND** the audio that was stopped remains stopped after the weather response plays

#### Scenario: No unpause after user stopped, then misroute or transient error

- **WHEN** the user says "Jarvis, stop" while audio is playing
- **AND** `PlaybackIntent` transitions to `UserStopped`
- **AND** on a subsequent turn the `/listen` pipeline returns an error (misroute, transient skill failure, ASR rejection)
- **THEN** the error-finalization path invokes end-of-listen
- **AND** end-of-listen sees `UserStopped` and does NOT resume
- **AND** the audio that was stopped remains stopped

#### Scenario: Resume failure does not change /listen response

- **WHEN** end-of-listen attempts the resume
- **AND** the resolver or Spotify Web API is unreachable or returns an error
- **THEN** the orchestrator logs a warning at WARN level
- **AND** the `/listen` response is unchanged (status, body, and `ok: true` flag are as they would be without the resume attempt)
- **AND** audio remains paused (user-recoverable via a subsequent voice command)

#### Scenario: Implicit resume resumes Spotify when provider is Spotify

- **WHEN** the voice pipeline resolves to a non-disruptive command (now_playing, weather, shopping add, …)
- **AND** `current_provider == Spotify` at end-of-listen
- **AND** `PlaybackIntent` was `ListenDucked`
- **THEN** the orchestrator calls `PUT /v1/me/player/play` on the Spotify Web API (no body — resume the existing context)
- **AND** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** the Spotify Connect stream resumes from the paused position
- **AND** `PlaybackIntent` transitions to `Playing`

### Requirement: Orchestrator ends the listen window on satellite cancel

The orchestrator SHALL expose `POST /listening/cancel` for the satellite to signal that a wake-driven listen window has ended without dispatching a `/listen`. The endpoint SHALL accept an empty body OR an optional `{ "token": <u64> }` field naming the listen window being cancelled. The endpoint SHALL return HTTP 200 with an empty JSON object on success. The endpoint SHALL be idempotent: a cancel for a listen window that has already ended (via `/listen`, an earlier `/listening/cancel`, or watchdog) SHALL succeed silently as a no-op.

On receipt, the orchestrator SHALL invoke end-of-listen exactly once per listen window. Repeated cancels for the same window SHALL NOT trigger duplicate end-of-listen invocations.

#### Scenario: Cancel after no-speech bail releases the duck

- **WHEN** the user says only the wake phrase ("hey jarvis")
- **AND** the satellite's first-window VAD bails on no-speech without dispatching `/listen`
- **AND** `PlaybackIntent` is `ListenDucked` (audio was playing at wake-detect time)
- **THEN** the satellite POSTs `/listening/cancel` to the orchestrator
- **AND** the orchestrator invokes end-of-listen
- **AND** end-of-listen resumes audio via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`

#### Scenario: Cancel when nothing was ducked is a no-op

- **WHEN** the satellite POSTs `/listening/cancel`
- **AND** `PlaybackIntent` is `Idle` or `UserStopped`
- **THEN** the orchestrator returns HTTP 200 with no resume call
- **AND** `PlaybackIntent` is unchanged

#### Scenario: Duplicate cancel for the same listen window is idempotent

- **WHEN** the satellite POSTs `/listening/cancel` for a listen window
- **AND** the orchestrator has already ended that window (via an earlier cancel, the watchdog, or a completed `/listen`)
- **THEN** the orchestrator returns HTTP 200
- **AND** does NOT trigger a second end-of-listen
- **AND** does NOT issue a duplicate resume call

### Requirement: Listen watchdog backstops missing cancel and listen

The orchestrator SHALL arm a per-listen-window watchdog timer when handling `/listening/start`. The watchdog SHALL be cancelled when either `/listen` completes for that window OR `/listening/cancel` arrives for that window. If neither happens within a configurable duration (`RADIOBOX_LISTEN_WATCHDOG_MS`, default **20000** ms) and there is no sign of life under that window's token, the watchdog SHALL fire and invoke end-of-listen for the abandoned window. A sign of life defers it rather than cancelling it: a `/listen` turn under that token that is still resolving defers the watchdog (bounded, re-checked at most every watchdog period) until the turn resolves, and a live follow-up window opened under that token defers it until the window's deadline plus a short grace has passed — so the watchdog measures abandonment from the last sign of life, never counts a slow turn's own LLM and TTS time against the window it opens, and still backstops a window that nothing else closed. The orchestrator SHALL log a WARN diagnostic when the watchdog fires (`listen_watchdog_fired token=<value>`), so abandoned listens are visible in activations and logs.

The watchdog SHALL be keyed by a per-window monotonic token (`listen_token`) so that a stale watchdog from a prior listen window cannot end a fresh window. The token SHALL be returned to the satellite in the `/listening/start` response and SHALL be echoed back in optional `token` fields on `/listen` and `/listening/cancel` requests. When the satellite omits the token (backwards compatibility with older builds), the orchestrator SHALL treat the cancel or listen as referring to the current window.

#### Scenario: Watchdog fires when satellite never POSTs /listen or /listening/cancel

- **WHEN** the orchestrator handles `/listening/start` and `PlaybackIntent` transitions to `ListenDucked`
- **AND** neither `/listen` nor `/listening/cancel` arrives for at least `RADIOBOX_LISTEN_WATCHDOG_MS`
- **THEN** the watchdog fires
- **AND** the orchestrator invokes end-of-listen for the abandoned window
- **AND** end-of-listen resumes audio via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`
- **AND** the orchestrator logs `listen_watchdog_fired` at WARN

#### Scenario: Watchdog is cancelled by /listen completion

- **WHEN** the orchestrator handles `/listening/start` and arms the watchdog
- **AND** `/listen` arrives within the watchdog window
- **AND** `/listen` completes (success or error)
- **THEN** the watchdog is cancelled
- **AND** the watchdog does NOT fire later
- **AND** end-of-listen runs exactly once via the `/listen` path

#### Scenario: Watchdog is cancelled by /listening/cancel

- **WHEN** the orchestrator handles `/listening/start` and arms the watchdog
- **AND** `/listening/cancel` arrives within the watchdog window
- **THEN** the watchdog is cancelled
- **AND** the watchdog does NOT fire later
- **AND** end-of-listen runs exactly once via the cancel path

#### Scenario: Watchdog defers to a live follow-up window

- **WHEN** the orchestrator handles `/listening/start` and arms the watchdog
- **AND** the `/listen` turn under that token takes longer than `RADIOBOX_LISTEN_WATCHDOG_MS` to resolve (cold LLM plus a long spoken list) and then opens a no-wake follow-up window whose deadline lies beyond the watchdog period
- **THEN** the watchdog does NOT fire while the turn is still resolving, nor while the follow-up window is live
- **AND** the follow-up window is still open when the user's reply arrives within its deadline, so the reply is routed as the answer rather than as a fresh utterance
- **AND** if no `/listening/cancel`, capture, or superseding wake closes the window, the watchdog fires once the window's deadline plus a short grace has passed and invokes end-of-listen (the held duck cannot outlive the window)

#### Scenario: Stale watchdog token does not end a fresh listen window

- **WHEN** the watchdog timer for listen window `N` fires after the orchestrator has already handled `/listening/cancel` for window `N` and a subsequent `/listening/start` minted window `N+1`
- **THEN** the firing watchdog observes that the current token is `N+1`, not `N`
- **AND** the watchdog does NOT invoke end-of-listen
- **AND** the watchdog logs a `listen_watchdog_stale` diagnostic at DEBUG and exits

#### Scenario: A superseded turn that fails does not end the newer listen window

- **GIVEN** `/listening/start` minted window `N` and ducked playback, and the turn for window `N` is still in flight (resolving, or speaking its reply)
- **AND** a second wake's `/listening/start` minted window `N+1` (a barge-in)
- **WHEN** the turn for window `N` ends without playing anything — a no-route reply, an empty or unavailable transcript, or a routed failure
- **THEN** its end-of-listen is made under token `N`, observes that the current token is `N+1`, and does nothing
- **AND** window `N+1` stays open and playback stays ducked
- **AND** no resume is issued until window `N+1` itself ends

### Requirement: Timer chime triggers volume ducking on the resolver

When a timer chime begins playing on the satellite, the orchestrator SHALL instruct the resolver to attenuate active playback volume by approximately 20 dB for the duration of the chime, then restore the original volume when the chime ends. This SHALL be a *volume* attenuation, NOT a pause — radio playback SHALL continue uninterrupted, only quieter.

This is a parallel triggering of the existing ducking-on-wake mechanism with two key differences:
1. The trigger is a timer firing on the orchestrator, not a wake-word detection on the satellite.
2. The mechanism is volume attenuation (preserving listening context), not pause/resume.

The wake-word ducking behaviour defined elsewhere in this capability SHALL remain unchanged.

The orchestrator SHALL issue the duck/restore exchanges unconditionally on every timer fire, whether or not content is playing; the decision of whether to actually attenuate is owned by the resolver and gated on the active content zone (see capability `speaker-zones`). When content is on the `living_room` zone, the resolver SHALL treat the duck as a no-op (voice feedback plays in the kitchen, a different room), and SHALL report that no ducking occurred. When content is on the `kitchen` zone, the resolver SHALL attenuate as described above. A no-op duck SHALL NOT change the chime outcome or the orchestrator's completion reporting.

The resolver SHALL resolve the active zone atomically with the duck action, serialized against zone switching, so that a zone change cannot interleave between the gate decision and the attenuation. A `/volume/restore` SHALL undo only an attenuation that a prior `/volume/duck` actually applied: if the zone was `living_room` at duck time (no-op), restore is also a no-op even if the zone has since changed to `kitchen`; if the zone was `kitchen` at duck time, restore undoes that attenuation even if the zone has since changed to `living_room`. This keeps the duck/restore pair balanced across a mid-chime zone switch.

#### Scenario: Chime fires while live radio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `playing` state with live BBC Radio 4 on the `kitchen` zone
- **THEN** the orchestrator POSTs to the resolver's volume-attenuate endpoint with delta=-20dB
- **AND** the satellite plays the chime WAV via its dedicated chime sink
- **AND** when the chime completes, the orchestrator POSTs to the resolver to restore the original volume
- **AND** mpv is never paused; playback position is unaffected

#### Scenario: Chime fires while content plays in the living room

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is `playing` with content on the `living_room` zone
- **THEN** the orchestrator still POSTs the volume-attenuate request
- **AND** the resolver does not attenuate the content (no-op, `ducked: false`)
- **AND** the satellite plays the chime WAV on the kitchen chime sink at full chime volume
- **AND** the living-room content volume is unaffected

#### Scenario: Chime fires while no audio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `idle` state
- **THEN** the orchestrator still POSTs the volume-attenuate request and, when the chime ends, the restore request
- **AND** the resolver treats both as no-ops (`ducked: false`, no prior duck to restore) and no volume changes
- **AND** the satellite plays the chime WAV via its dedicated chime sink

#### Scenario: Chime fires while a podcast is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is playing a podcast (Tier 1 RSS, mpv with seekable position) on the `kitchen` zone
- **THEN** the orchestrator instructs volume attenuation as for live radio
- **AND** the podcast continues playing at reduced volume during the chime
- **AND** the podcast position is unaffected by the chime
- **AND** original volume is restored when the chime ends

#### Scenario: Restore-volume failure does not change chime outcome

- **WHEN** a chime fires and the duck succeeds
- **AND** the chime completes
- **AND** the restore-volume call to the resolver fails (e.g. resolver crashed mid-chime)
- **THEN** the orchestrator logs a WARN-level diagnostic
- **AND** the chime is reported as completed in the orchestrator's logs
- **AND** the user-visible state is "audio is quieter than expected" (recoverable via voice command)

### Requirement: Listen-window state is owned by a single orchestrator module

The orchestrator SHALL manage the listen-window lifecycle — token mint, intent transition (idle / playing / user-stopped / listening), the chime "ducked-for-listen" flag, and the watchdog task — through a single owning module. Every entry point that observes or mutates this state (`POST /listening/start`, `POST /listening/cancel`, `POST /listen`, the watchdog timeout task, TTS-only end-of-listen paths in `say.rs` and `whatsapp_inbound.rs`, and skill dispatch sites that record a provider as currently playing) SHALL reach the state only through this module's interface — never via separate `ServerState` fields, free functions, or coordinator flags.

This is a structural invariant making the safety arguments from the archived `playback-intent-state-machine` design (atomic token claim, "duck iff we will restore", watchdog keyed by token, end-of-listen single-fire) enforceable by one module rather than implicit across call sites. It does NOT change any externally observable behaviour — the existing scenarios in this spec (token round-trip, cancel idempotency, stale-watchdog rejection, chime restore/silence) continue to apply byte-for-byte.

#### Scenario: ServerState exposes a single listen-window handle

- **WHEN** a contributor inspects `ServerState` in the orchestrator crate
- **THEN** there is exactly one field carrying listen-window state (a handle to the owning module — e.g. `listen_window: Arc<ListenWindow>`)
- **AND** there is no separate `playback_intent`, `current_listen_token`, or `listen_token_counter` field on `ServerState`
- **AND** the chime coordinator does not expose a `ducked_for_listen` flag on its public surface — the duck-state bookkeeping lives inside the listen-window module

#### Scenario: All HTTP and watchdog entry points route through the single module

- **WHEN** a contributor greps the orchestrator crate for direct manipulation of the token counter, the `PlaybackIntent` enum, or the chime duck flag
- **THEN** every match is inside the owning module's source file
- **AND** `http/listening.rs`, `http/listen/`, `http/say.rs`, `whatsapp_inbound.rs`, the watchdog task, and skills that record a provider as playing reach that state only through the module's public methods; the state's fields are private to the module

#### Scenario: All pre-existing listen-window scenarios still pass

- **WHEN** the orchestrator's listen-window tests run after the refactor — `chime::tests::restore_after_listen_*`, the `PlaybackIntent` state-machine tests, and the `/listening/cancel` idempotency tests in `http/listening.rs`
- **THEN** every assertion passes without modification
- **AND** the spec scenarios already defined in this capability (cancel idempotency, stale-watchdog rejection, chime restore-or-silence) continue to hold against the refactored implementation

### Requirement: The follow-up window holds the wake duck open across the turn boundary

When a turn opens a no-wake follow-up window, the system SHALL hold the existing wake-induced duck open across the clarifying prompt and the re-armed capture, rather than restoring playback at the end of the originating turn and re-ducking when the follow-up capture opens. The duck SHALL be restored exactly once, when the follow-up window closes — whether it closes on a resolved reply, on deadline expiry, or on a superseding wake.

This keeps the user from talking over un-ducked playback during a clarification, and avoids an audible playback-level bump in the gap between the prompt and the reply. It reuses the existing duck/restore mechanism owned by the orchestrator's listen-window state (absorbed into `Conversation`); it does not introduce a second ducking path.

#### Scenario: Duck is held across the prompt and the follow-up capture

- **WHEN** a turn ducks playback and then opens a follow-up window
- **THEN** playback remains ducked through the clarifying prompt and the re-armed capture
- **AND** there is no restore-then-re-duck bump between the original turn and the follow-up

#### Scenario: Duck is restored once when the follow-up closes

- **WHEN** the follow-up window closes (resolved reply, deadline expiry, or superseding wake)
- **THEN** the duck is restored exactly once
- **AND** playback returns to its pre-duck level

### Requirement: A duck survives the resolver replacing mpv

While an attenuation applied by `/volume/duck` is in effect, a resolver-initiated replacement of mpv for the same content on the same zone (a watchdog or backoff respawn, a live-shim swap, or a seek that swaps streams) SHALL start the new mpv at the attenuated level. The duck SHALL end only as it does today, with `/volume/restore` when the chime ends, which returns playback to the pre-duck level. A fresh `/play` is not a replacement and is out of scope.

#### Scenario: A stall respawn during a timer chime stays quiet

- **WHEN** a timer chime has ducked live radio playing on the `kitchen` zone
- **AND** the stream stalls and the watchdog respawns mpv before the chime ends
- **THEN** the respawned stream plays at the attenuated level, not at full volume under the chime
- **AND** when the chime ends, `/volume/restore` returns playback to the pre-duck level

