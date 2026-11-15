# speaker-zones Specification

## Purpose

Defines the two named output zones (`kitchen` and `living_room`) and the resolver's ability to route content between them by voice command. The kitchen zone plays through the XVF3800 DAC → A10 MkII. The living room zone streams over AirPlay 2 to the Onkyo TX-NR6100. Voice feedback (TTS, earcons, chimes) is always pinned to the kitchen zone regardless of where content is playing.
## Requirements
### Requirement: Two named output zones are defined

The satellite SHALL define exactly two content output zones, each backed by a PipeWire sink:

- `kitchen` — a PipeWire ALSA sink on `hw:CARD=Array` (the XVF3800 DAC) → A10 MkII. PipeWire owns the card as the single mixer. The XVF chip's hardware AEC is preserved because it references its own USB-in playback signal, which PipeWire supplies.
- `living_room` — a PipeWire **pipe-sink** (PCM → FIFO) bridged to the Onkyo TX-NR6100 by a **`pyatv` AirPlay-2 sender sidecar** (`radiobox-airplay` container) that reads the FIFO and streams over AirPlay 2. This zone has no AEC. The Onkyo is AirPlay-2-only (legacy RAOP is refused), so a HAP-capable sender (pyatv) is required; the receiver is woken from standby via eISCP and auto-selects its AirPlay input.

All satellite audio — content (mpv, librespot), voice feedback (piper, earcon, ack, chime), and wakeword capture — routes through PipeWire; PipeWire is the sole owner of the XVF3800 card. The legacy dmix / audio-tee / `xvf_audio_profile` topology is removed (decommission record: `openspec/changes/archive/`'s `pipewire-airplay-zones` change; see also capability `xvf-audio-profile`).

The `living_room` sink SHALL be configured with the receiver's address from deployment configuration (not hard-coded in code), and SHALL NOT depend on mDNS/Avahi discovery being reachable across the container boundary.

#### Scenario: Both zone sinks are present after deploy

- **WHEN** the satellite stack is deployed and the PipeWire container is running
- **THEN** the PipeWire graph exposes a `kitchen` sink bound to `hw:CARD=Array` (the XVF DAC)
- **AND** the PipeWire graph exposes a `living_room` pipe-sink, and the `radiobox-airplay` (pyatv) sidecar is configured for the Onkyo at the address from deployment config
- **AND** wakeword detection over music continues to meet today's bar (XVF hardware AEC preserved)

#### Scenario: living_room sink address comes from configuration

- **WHEN** the Onkyo's address is changed in deployment configuration and the deploy is re-run
- **THEN** the `radiobox-airplay` sidecar targets the new Onkyo address
- **AND** no source-code change is required

### Requirement: Voice command selects the active content zone with live re-routing

The system SHALL let the user select which zone plays content by voice — phrasings of the form "set/put/move the speaker/audio/music to {the living room | the kitchen}" (and "play this in the {living room|kitchen}"). On selection, the resolver SHALL move the currently-playing content onto the target zone's sink. Spotify content SHALL be moved WITHOUT restarting librespot: its stream node is retargeted onto the new sink. BBC content SHALL be moved by killing mpv and respawning it on the target zone's sink, because WirePlumber does not relocate a running mpv's stream (verified 2026-06-09): on-demand content resumes at its current position, rounded down to the whole second, and live radio rejoins the live edge. Subsequent content playback SHALL start on the selected zone.

A short audible gap during the move is acceptable; librespot SHALL NOT be killed or exit as a result of the move.

#### Scenario: Switch in-flight playback to the living room

- **WHEN** BBC Radio 4 is playing on the `kitchen` zone
- **AND** the user says "set the speaker to the living room"
- **THEN** the resolver kills mpv and respawns it on the `living_room` (Onkyo) sink at the live edge
- **AND** audio resumes from the Onkyo
- **AND** the active zone is now `living_room`

#### Scenario: Switch an in-flight BBC episode keeps its position

- **WHEN** a BBC on-demand episode is playing on the `kitchen` zone at 2 minutes 5.7 seconds in
- **AND** the user says "set the speaker to the living room"
- **THEN** the resolver kills mpv and respawns it on the `living_room` (Onkyo) sink starting at 2 minutes 5 seconds
- **AND** `/state` reports the same episode `playing`

#### Scenario: Switch in-flight Spotify back to the kitchen

- **WHEN** Spotify is playing on the `living_room` zone via librespot
- **AND** the user says "set the speaker to the kitchen"
- **THEN** the resolver moves the librespot content node onto the `kitchen` (XVF) sink
- **AND** librespot is not restarted
- **AND** the active zone is now `kitchen`

#### Scenario: Newly started content opens on the selected zone

- **WHEN** the active zone is `living_room` and nothing is playing
- **AND** the user starts BBC Radio 4
- **THEN** playback begins on the `living_room` (Onkyo) sink

### Requirement: Switching to and from the living room drives the Onkyo AirPlay session lifecycle

The Onkyo is a shared living-room receiver (normally on another input, e.g. TV) and a high-power amp, so the system SHALL only commandeer it while content is actually routed there, and SHALL hand it back when content leaves. The `radiobox-airplay` sidecar owns the AirPlay session and the receiver control; the resolver SHALL drive that lifecycle from the zone switch (it is NOT eager — the sidecar SHALL stay idle, neither powering on nor streaming, until told).

On switching content INTO `living_room`, the resolver SHALL command the sidecar to **start** a session, which SHALL, in order: (1) power the Onkyo on (eISCP `PWR01`); (2) read and remember the receiver's current input; (3) switch the receiver to its AirPlay input; (4) begin streaming the `living_room` pipe-sink FIFO over AirPlay 2. The session start SHALL happen **before** the content node is retargeted onto the `living_room` sink, so the sidecar is reading the FIFO before the pipe-sink begins writing it (no audio is written into a FIFO nobody drains).

On switching content OUT of `living_room` (an explicit switch to `kitchen`, or an automatic fallback — see the unreachable/disconnect requirement), the resolver SHALL retarget the content node off the `living_room` sink **first**, then command the sidecar to **stop** the session, which SHALL: (1) restore the receiver to the remembered input; (2) power the Onkyo off (eISCP `PWR00`). Session start/stop SHALL be idempotent. A start that fails SHALL abort the switch (the resolver SHALL NOT report a successful switch into a room that is not actually streaming); a stop is best-effort (the switch away has already succeeded).

The sidecar's FIFO reader SHALL stream the *live* pipe-sink without blocking on an empty FIFO: it SHALL pace to the receiver's real-time clock and fill genuine underruns with bounded silence (never blocking the decoder, which would underrun the AirPlay clock and truncate or silence audio), and SHALL pass real audio through unmodified.

#### Scenario: Switching into the living room powers on and engages AirPlay before content flows

- **WHEN** the user says "set the speaker to the living room" and the Onkyo is reachable but in standby (on its TV input)
- **THEN** the resolver commands the sidecar to start a session
- **AND** the sidecar powers the Onkyo on, remembers the TV input, switches it to AirPlay, and begins reading the `living_room` FIFO
- **AND** the resolver retargets content onto the `living_room` sink only after the session has started
- **AND** audio is audible on the Onkyo

#### Scenario: Switching back to the kitchen restores the Onkyo's input and powers it off

- **WHEN** content is on `living_room` and the user says "set the speaker to the kitchen"
- **THEN** the resolver retargets content onto the `kitchen` sink first
- **AND** then commands the sidecar to stop the session, which restores the Onkyo's remembered input and powers it off

#### Scenario: A failed session start aborts the switch

- **WHEN** the user requests `living_room` and the sidecar cannot start the session (e.g. the AirPlay handshake fails)
- **THEN** the resolver does not report a successful switch
- **AND** content stays on the `kitchen` zone

#### Scenario: Live FIFO underruns do not truncate or silence playback

- **WHEN** content is streaming to the Onkyo and the pipe-sink momentarily has no data to write
- **THEN** the sidecar's reader emits bounded silence rather than blocking the decoder
- **AND** playback continues without the AirPlay clock underrunning (no "very short" or silent output)
- **AND** when real audio resumes it is streamed unmodified at real time

### Requirement: An unreachable living-room receiver does not brick playback

A powered-off or off-network Onkyo is a routine event. When the user requests `living_room` but the `pyatv` sidecar cannot establish an AirPlay session with the receiver, the system SHALL NOT silently drop audio. The resolver SHALL keep content on the `kitchen` zone, leave the persisted active zone as `kitchen`, and surface the failure (so the voice skill can speak an "I can't reach the living room speaker" style response). If the AirPlay session drops mid-playback while the active zone is `living_room`, the resolver SHALL fall content back to the `kitchen` sink rather than leaving playback silent.

Reachability SHALL be determined by the `pyatv` sidecar — whether the Onkyo is discoverable (mDNS, on the shared subnet) and an AirPlay session can be established — surfaced to the resolver (e.g. a sidecar status endpoint and/or the result of attempting a stream), not inferred from silence guesses. The resolver SHALL check reachability *before* moving content on a switch request, and the sidecar SHALL report a dropped session for the duration of living-room playback.

#### Scenario: Switch to living room fails when the Onkyo is unreachable

- **WHEN** the Onkyo is powered off (the `pyatv` sidecar reports it unreachable — not discoverable / no session)
- **AND** the user says "set the speaker to the living room"
- **THEN** the resolver detects the sink is not reachable before moving content
- **AND** the resolver does not move content off the `kitchen` sink
- **AND** the persisted active zone remains `kitchen`
- **AND** the resolver reports the switch as failed (not silently succeeded)

#### Scenario: Mid-stream AirPlay disconnect falls back to kitchen

- **WHEN** content is playing on the `living_room` zone
- **AND** the `pyatv` sidecar reports the AirPlay session dropped (receiver powered off or left the network)
- **THEN** the resolver moves content back to the `kitchen` sink
- **AND** playback continues audibly in the kitchen rather than going silent

#### Scenario: Boot with persisted living_room while the Onkyo is off

- **WHEN** the persisted active zone is `living_room`
- **AND** the resolver starts while the Onkyo is unreachable
- **THEN** the effective zone for the session is `kitchen` (content does not start on a dead sink)
- **AND** the persisted preference is not overwritten (it returns to `living_room` once reachable)

### Requirement: Voice feedback always plays on the kitchen zone

TTS, the wake earcon, canned acknowledgements, and the timer chime SHALL always play on the `kitchen` sink, regardless of the active content zone. Under full PipeWire these are graph clients, so the invariant SHALL be enforced by a WirePlumber routing rule: each voice-feedback producer SHALL set a recognizable, explicit stream property (`media.role=Notification` and/or a dedicated `application.name`/`media.name`), and a WirePlumber rule SHALL pin streams matching those properties to the `kitchen` sink permanently — the zone selection SHALL NOT move them. The default routing for any stream that does NOT match a content-zone target SHALL be kitchen-safe, so a misconfigured or unrecognized voice-feedback stream falls back to the kitchen rather than the living room.

#### Scenario: TTS stays in the kitchen while content is in the living room

- **WHEN** content is playing on the `living_room` zone
- **AND** the orchestrator speaks a TTS response
- **THEN** the TTS audio plays on the `kitchen` sink
- **AND** the content continues on the `living_room` sink

#### Scenario: Chime and earcon stay local regardless of zone

- **WHEN** the active content zone is `living_room`
- **AND** a wake earcon or timer chime fires
- **THEN** the earcon/chime plays on the `kitchen` sink

#### Scenario: Unrecognized stream fails safe to the kitchen

- **WHEN** a stream reaches PipeWire without a recognized content-zone target (e.g. a voice-feedback producer that failed to set its routing property)
- **THEN** the WirePlumber default routes it to the `kitchen` sink
- **AND** it never plays to the `living_room` (Onkyo) sink by default

### Requirement: The active zone persists across restarts

The resolver SHALL persist the active content zone *preference* and restore it on startup. When no persisted value exists (first boot), the default preference SHALL be `kitchen`, reproducing today's single-speaker behaviour. The resolver SHALL expose the current zone for status/observability.

On startup the resolver SHALL reconcile the persisted/default preference against the sinks actually present in the PipeWire graph (startup sink discovery). If the preferred zone's sink is absent (e.g. `kitchen` on a host with no XVF card, such as UTM; or a dead `living_room`), the resolver SHALL use an available sink as the *effective* zone for that session WITHOUT overwriting the persisted preference. This makes a `kitchen`-default coherent on hosts where only `living_room` exists.

#### Scenario: Zone survives a resolver restart

- **WHEN** the user has set the active zone to `living_room`
- **AND** the resolver container restarts
- **THEN** the restored active zone is `living_room`

#### Scenario: First boot defaults to kitchen

- **WHEN** the resolver starts with no persisted zone state and the `kitchen` sink is present
- **THEN** the active zone is `kitchen`

#### Scenario: Preferred sink absent falls to an available sink (UTM)

- **WHEN** the resolver starts with a `kitchen` preference but only the `living_room` sink exists in the graph (e.g. UTM, no XVF card)
- **THEN** the effective session zone is `living_room` (content plays to the only available sink)
- **AND** the persisted preference remains `kitchen`

#### Scenario: Current zone is queryable

- **WHEN** a client requests the current output zone from the resolver
- **THEN** the resolver returns the active zone (`kitchen` or `living_room`)

#### Scenario: Zone query when PipeWire is unavailable

- **WHEN** the PipeWire socket is unreachable from the resolver
- **AND** a client requests the current output zone
- **THEN** the resolver reports the persisted preference together with an indication that no sink is currently active (it does not claim content is playing to a zone that has no live sink)

### Requirement: Resolver exposes endpoints to get and set the active zone

The resolver SHALL expose `GET /output/zone` returning the current zone, and `POST /output/zone` with body `{ "zone": "kitchen" | "living_room" }` that re-routes active content, persists the choice, and returns the new zone. An unknown zone value SHALL be rejected with HTTP 400 and an error envelope.

#### Scenario: POST sets and returns the new zone

- **WHEN** a client POSTs `{ "zone": "living_room" }` to `/output/zone`
- **THEN** the resolver re-routes active content to the `living_room` sink, persists the choice, and responds `{ "zone": "living_room" }` with HTTP 200

#### Scenario: Unknown zone is rejected

- **WHEN** a client POSTs `{ "zone": "bedroom" }` to `/output/zone`
- **THEN** the resolver responds HTTP 400 with an error envelope
- **AND** the active zone is unchanged

### Requirement: Ducking applies only when content shares the kitchen speaker

The resolver SHALL gate ducking on the active content zone. When content is on the `kitchen` sink (sharing the speaker with voice feedback), `POST /volume/duck` SHALL attenuate content as today and `POST /volume/restore` SHALL undo it. When content is on the `living_room` sink, `POST /volume/duck` SHALL be a no-op and report that no ducking occurred (`ducked: false`), because voice feedback is in a different room. The orchestrator SHALL continue to call `/volume/duck` and `/volume/restore` unconditionally; the zone gate lives entirely in the resolver.

Ducking SHALL operate on the content player's own volume (mpv's per-instance `volume` property), which is independent of the sink the node is on. This attenuation travels with the player node across a zone switch, so `/volume/restore` SHALL undo exactly the attenuation a prior `/volume/duck` actually applied (tracked by a `wasDucked` flag captured at duck time), regardless of the zone at restore time — no per-zone (amixer vs PipeWire) bookkeeping is involved in duck/restore.

#### Scenario: Duck attenuates when content is in the kitchen

- **WHEN** content is playing on the `kitchen` zone
- **AND** the orchestrator POSTs `/volume/duck`
- **THEN** the resolver attenuates the content stream by approximately 20 dB
- **AND** the response reports `ducked: true`

#### Scenario: Duck is a no-op when content is in the living room

- **WHEN** content is playing on the `living_room` zone
- **AND** the orchestrator POSTs `/volume/duck`
- **THEN** the resolver does not attenuate the content stream
- **AND** the response reports `ducked: false`
- **AND** a subsequent `/volume/restore` is also a no-op

#### Scenario: Zone switch between duck and restore stays balanced

- **WHEN** content is on `kitchen` and `/volume/duck` attenuates the player (`ducked: true`)
- **AND** the active zone switches to `living_room` before the chime ends
- **THEN** `/volume/restore` still restores the player's pre-duck volume (the attenuation it actually applied), even though the zone is now `living_room`
- **AND** a duck that was a no-op (zone was `living_room` at duck time) is not "restored" into an attenuation if the zone later becomes `kitchen`

### Requirement: Volume control follows the active content zone

"Louder/quieter" SHALL adjust the speaker the content is currently on. When the active zone is `kitchen`, the resolver SHALL adjust the XVF ALSA mixer (today's `amixer` path). When the active zone is `living_room`, the resolver SHALL adjust the volume via the `pyatv` sidecar (`set_volume`, 0–100%), which propagates to the Onkyo over AirPlay. The resolver SHALL cap the living-room volume at a safe maximum (the Onkyo is a high-power amplifier). No eISCP control of the receiver SHALL be required for volume.

#### Scenario: Louder in the living room adjusts the AirPlay sink

- **WHEN** the active content zone is `living_room`
- **AND** a "louder" volume command arrives
- **THEN** the resolver raises the living-room volume via the `pyatv` sidecar (`set_volume`), within the safe cap
- **AND** the Onkyo's playback volume increases
- **AND** no `amixer` call is made for this adjustment

#### Scenario: Louder in the kitchen adjusts the XVF mixer

- **WHEN** the active content zone is `kitchen`
- **AND** a "louder" volume command arrives
- **THEN** the resolver raises the XVF ALSA mixer as today

### Requirement: Sole ownership of the XVF3800 is exclusive and survives reboot

The "PipeWire is the sole owner of the XVF3800 card" invariant SHALL be enforced as **exclusive** ownership by the `radiobox-pipewire` container: no second PipeWire daemon (in particular, a host login-session `pipewire`/`wireplumber`) may claim the card. This invariant SHALL hold — i.e. the `kitchen` zone remains playable — across a satellite **reboot**, and a **USB re-enumeration** of the XVF3800 SHALL NOT allow a second daemon to seize the card. A play to the `kitchen` sink SHALL reach the XVF DAC hardware (the playback PCM opens and clocks samples) rather than succeeding at the graph level while producing silence.

> Scope note: the contention *cause* of re-enumeration wedges (a host daemon grabbing the card) is removed by this requirement. Auto-healing a *contention-free* engine self-wedge after re-enumeration (the udev self-heal, design D4) is deferred to `.scratch/xvf-udev-self-heal-producer-resync/` and is NOT guaranteed by this change.

#### Scenario: Kitchen audio works after a reboot

- **WHEN** the satellite is rebooted and the stack comes back up
- **THEN** the `radiobox-pipewire` container is the only owner of the XVF3800 card (no host-session daemon has claimed it)
- **AND** a voice-feedback play (TTS/earcon) to the `kitchen` zone is audible on the A10
- **AND** the kitchen playback PCM reaches `state: RUNNING` with an advancing `hw_ptr` (not a hung or silent stream)

#### Scenario: No host daemon seizes the card after the XVF re-enumerates

- **WHEN** the XVF3800 re-enumerates on the USB bus while the stack is running (replug or chip reboot)
- **THEN** no host login-session `pipewire`/`wireplumber` claims the card (the host units stay masked, so only the container can own it)
- **AND** the contention failure mode — the container spin-looping on `No such device` because a second daemon holds the card — does not occur
- **NOTE** auto-recovery of a *contention-free* engine self-wedge (the container failing to re-acquire on its own, absent any second daemon) is the deferred D4 self-heal; see `.scratch/xvf-udev-self-heal-producer-resync/`

#### Scenario: A producer play does not hang on a contended card

- **WHEN** a producer (piper TTS, mpv, librespot) plays to the `kitchen` zone
- **THEN** the play opens the XVF sink and completes in bounded time
- **AND** it does NOT block indefinitely waiting for a card held by a second daemon

### Requirement: A zone reroute keeps a paused stream paused

When BBC content is paused, moving it to another zone SHALL keep it paused. This covers an explicit zone switch and the automatic fallback to the `kitchen` zone when the living-room receiver drops. The moved content SHALL NOT become audible on the new zone until the next `/unpause`. That `/unpause` SHALL resume the same content on the new zone without a new `/play`, with on-demand content near its paused position. Content that was playing when it was moved SHALL keep playing, as today.

A voice zone switch still ends playing. The orchestrator pauses playback for the listen window on every wake and resumes it at the end of the window. The zone switch SHALL NOT cancel that resume, so the moved content starts on the new zone after the spoken reply.

#### Scenario: Switching zones while paused stays paused

- **WHEN** a BBC episode is paused on the `kitchen` zone (the user said "pause")
- **AND** the zone is switched to `living_room` and the receiver is reachable
- **THEN** the content moves to the `living_room` sink and stays paused, with no audio on either zone
- **AND** `/state` reports `paused`
- **AND** a later `/unpause` resumes the episode on the `living_room` sink near its paused position, without a new `/play`

#### Scenario: A living-room drop while paused falls back to the kitchen paused

- **WHEN** content is paused on the `living_room` zone
- **AND** the `pyatv` sidecar reports the AirPlay session dropped
- **THEN** the resolver moves the content back to the `kitchen` sink and it stays paused
- **AND** a later `/unpause` resumes it on the `kitchen` sink

#### Scenario: A voice zone switch resumes after the reply

- **WHEN** BBC Radio 4 is playing on the `kitchen` zone
- **AND** the user wakes the box and says "set the speaker to the living room"
- **THEN** the content moves to the `living_room` sink while still paused for the listen window
- **AND** when the listen window ends after the spoken reply, the orchestrator's usual end-of-listen resume starts it playing on the `living_room` sink

