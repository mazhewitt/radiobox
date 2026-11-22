# spotify-degraded-stop Specification

## Purpose

Ensures a user-initiated "stop"/"pause" still halts the kitchen speaker when the orchestrator's Spotify Web API access is `Degraded` (refresh token revoked/unauthorised), by falling back to a privilege-separated host force-stop trigger that restarts `radiobox-librespot`.

This capability is a sibling of `spotify-speaker-reclaim`: both are privilege-separated host triggers driven by the orchestrator, but they are distinct units with distinct sentinels. Force-stop fires on `Degraded` and is restart-only (no credential restore); reclaim fires on `DeviceNotFound` and additionally restores the kitchen credential blob. See `spotify-speaker-reclaim` for the reclaim side.

## Requirements

### Requirement: Voice stop halts the speaker when the Spotify Web API is degraded

When a **user-initiated** stop or pause is dispatched while `current_provider == Spotify`, the orchestrator SHALL issue the normal `PUT /v1/me/player/pause` Web API call, unless a pre-flight check already finds the client `Degraded`, in which case it SHALL skip the Web API call and fall back directly. If that call (or the pre-flight check) reports `SpotifyError::Degraded` (the orchestrator's Spotify refresh token is revoked or otherwise unauthorised), the orchestrator SHALL fall back to halting the speaker by signalling the host force-stop trigger (per the requirement below), which restarts `radiobox-librespot` and thereby drops the autonomous Connect session. The orchestrator SHALL speak a confirmation that the speaker is being stopped. This fallback SHALL apply only to user-initiated stop/pause intents; background audio-ducking `pause`/`unpause` calls SHALL NOT trigger it and SHALL remain best-effort.

#### Scenario: Degraded stop force-stops the speaker

- **GIVEN** `current_provider == Spotify` and music is playing on the kitchen `Radiobox` device
- **AND** the orchestrator's Spotify client is in the `Degraded` state (refresh token revoked)
- **WHEN** the user utters "stop"
- **THEN** the orchestrator's pre-flight degraded check short-circuits before any Web API call (or, if the token is revoked between that check and the call, `PUT /v1/me/player/pause` returns `Degraded`)
- **AND** the orchestrator signals the host force-stop trigger
- **AND** `radiobox-librespot` is restarted, dropping the Connect session so playback stops
- **AND** the orchestrator speaks a confirmation that the speaker is being stopped

#### Scenario: Degraded play still speaks the authorisation error (unchanged)

- **GIVEN** the orchestrator's Spotify client is in the `Degraded` state
- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** the orchestrator speaks the existing "Spotify isn't authorised" error
- **AND** no force-stop trigger is signalled (play/resume cannot be served on a dead token)

#### Scenario: Background ducking pause does not force-stop

- **GIVEN** the orchestrator's Spotify client is in the `Degraded` state
- **WHEN** a wake word fires and the orchestrator issues a background ducking `pause`
- **THEN** the ducking pause fails best-effort and is logged
- **AND** no force-stop trigger is signalled and `radiobox-librespot` is NOT restarted

### Requirement: Force-stop is driven by a privilege-separated host trigger

Because the orchestrator runs unprivileged inside its own container and cannot restart a host systemd unit, the force-stop SHALL be privilege-separated: the orchestrator SHALL only drop a sentinel file into a shared host-bind-mounted directory; a host-side `.path` unit SHALL watch that sentinel and run a oneshot that performs `systemctl restart radiobox-librespot` and then consumes the sentinel. The orchestrator-side signal SHALL be cooldown-guarded so repeated "stop" utterances cannot storm the restart. The host trigger SHALL be installed only where `librespot_enabled`.

#### Scenario: Orchestrator signals the host trigger, which restarts librespot

- **WHEN** the orchestrator decides to force-stop the speaker
- **THEN** it writes a force-stop sentinel file into the shared trigger directory
- **AND** the host `.path` unit fires its oneshot
- **AND** the oneshot runs `systemctl restart radiobox-librespot`
- **AND** the oneshot consumes (removes) the sentinel after running

#### Scenario: Repeated stops within the cooldown do not restart twice

- **GIVEN** a force-stop signal has just fired
- **WHEN** the user utters "stop" again within the cooldown window
- **THEN** the orchestrator does NOT rewrite the sentinel
- **AND** `radiobox-librespot` is not restarted a second time within the window

### Requirement: Force-stop restarts only and does not restore credentials

The force-stop oneshot SHALL restart `radiobox-librespot` only. It SHALL NOT restore the kitchen credential blob into librespot's cache — that credential-restore behaviour belongs solely to the `spotify-speaker-reclaim` capability, which fires on `DeviceNotFound`, not on `Degraded`. The force-stop trigger and the reclaim trigger SHALL be distinct units with distinct sentinels, so a degraded token never causes a credential restore.

#### Scenario: Force-stop does not touch the credential cache

- **WHEN** the force-stop oneshot runs
- **THEN** it restarts `radiobox-librespot` without writing to the librespot credential cache
- **AND** the kitchen credential blob restore (a reclaim action) is not performed

#### Scenario: Force-stop and reclaim are independent triggers

- **GIVEN** both the force-stop and reclaim host triggers are installed
- **WHEN** a `Degraded` stop signals the force-stop sentinel
- **THEN** only the force-stop oneshot runs (restart-only)
- **AND** the reclaim oneshot (credential restore + restart) does not run
- **AND** conversely a `DeviceNotFound` play signals only the reclaim sentinel
