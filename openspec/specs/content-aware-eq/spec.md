# content-aware-eq Specification

## Purpose
Automatically match the connected speaker's equaliser to what is playing — a
speech-tuned curve for talk stations, podcasts, and on-demand programmes, and a
music-tuned curve for music stations and tracks — so the household never has to
switch the speaker's EQ preset by hand. The switch is a best-effort, LAN-local side
effect of the existing play paths and never affects playback itself.

## Requirements

### Requirement: Speaker EQ adapts to the content being played

On a successful play, the orchestrator SHALL classify the content as either **music**
or **speech** and switch the connected speaker's equaliser to the preset configured
for that profile, so spoken content is rendered with a speech-tuned curve and music
with a music-tuned curve. Classification SHALL be evaluated on the play that starts
the content. The switch SHALL be applied as a side effect that does NOT gate, delay,
or alter the playback itself.

The A10 LinkPlay EQ switch SHALL be gated on the active content zone (see capability
`speaker-zones`). EQ control SHALL be applied only when the active zone is `kitchen`
(the A10 is the live speaker). When the active zone is `living_room` (content is on the
Onkyo over AirPlay), the orchestrator SHALL NOT send EQ commands to the A10 — the A10
is silent and the Onkyo's rendering is not controlled by this path. On switching the
active zone back to `kitchen`, the next play (or zone switch) SHALL re-apply EQ for the
current content as normal.

#### Scenario: Playing a music station selects the music preset

- **WHEN** a successful play starts a BBC music station (e.g. Radio 1)
- **AND** the active content zone is `kitchen`
- **THEN** the orchestrator switches the speaker EQ to the configured music preset (default `Dance`)

#### Scenario: Playing a speech station selects the speech preset

- **WHEN** a successful play starts a BBC talk station (e.g. Radio 4)
- **AND** the active content zone is `kitchen`
- **THEN** the orchestrator switches the speaker EQ to the configured speech preset (default `Spoken Word`)

#### Scenario: No EQ command is sent when content is on the living room

- **WHEN** a successful play starts while the active content zone is `living_room`
- **THEN** the orchestrator sends no `EQOn`/`EQLoad` command to the A10
- **AND** playback on the Onkyo is unaffected

### Requirement: Content is classified as music or speech by its source

The orchestrator SHALL map the now-playing content to a music/speech profile by its
source, without consulting the language model:

- **Music:** BBC Radio 1, 2, 3, 6 Music, 1Xtra, and Asian Network; Spotify tracks,
  albums, playlists, and artists.
- **Speech:** BBC Radio 4, 4 Extra, 5 Live, and World Service; **all** BBC on-demand
  programmes regardless of originating station; Spotify podcasts (shows and episodes).

An unknown or unrecognised live station SHALL default to **speech** as the safe
default. Station name aliases (e.g. "radio 1") SHALL be resolved to their canonical
station id before classification.

#### Scenario: Each BBC music station classifies as music

- **WHEN** the played station is one of Radio 1, Radio 2, Radio 3, 6 Music, 1Xtra, or Asian Network
- **THEN** the content is classified as music

#### Scenario: Each BBC talk station classifies as speech

- **WHEN** the played station is one of Radio 4, Radio 4 Extra, 5 Live, or World Service
- **THEN** the content is classified as speech

#### Scenario: BBC on-demand always classifies as speech

- **WHEN** a BBC on-demand programme is played, even one originating from a music station
- **THEN** the content is classified as speech

#### Scenario: Spotify podcasts are speech, music otherwise

- **WHEN** a Spotify show or episode is played
- **THEN** the content is classified as speech
- **WHEN** a Spotify track, album, playlist, or artist is played
- **THEN** the content is classified as music

#### Scenario: Unknown live station defaults to speech

- **WHEN** a live station with no recognised id is played
- **THEN** the content is classified as speech

### Requirement: The EQ preset is applied on every play

The orchestrator SHALL send the EQ commands on every successful play (subject
to the zone gate), regardless of whether the newly-classified profile matches
the previous play's. No profile state is remembered between plays. This
guarantees the speaker's EQ re-arms after a power-cycle (the speaker ships
with EQ globally off) even when the user keeps listening to the same content
class.

#### Scenario: Consecutive same-profile plays each re-apply the EQ

- **WHEN** two speech plays start in succession with no intervening music play
- **THEN** the speaker EQ commands are sent on both plays

#### Scenario: EQ re-arms after a speaker power-cycle

- **WHEN** the speaker is power-cycled (EQ resets to globally off) and the next
  play is the same content class as the last play before the cycle
- **THEN** the orchestrator still sends `EQOn` + `EQLoad`, restoring the EQ

### Requirement: EQ switching is best-effort and never affects playback

Switching the speaker EQ SHALL be best-effort and asynchronous: it SHALL NOT add
latency to, block, or fail the play turn. If the speaker is unreachable, slow, or
returns an error, the orchestrator SHALL log a warning and continue; the playback
result SHALL be unaffected. Because EQ is applied on every play, a failed
attempt is naturally retried on the next play.

#### Scenario: Unreachable speaker does not break playback

- **WHEN** a play succeeds but the speaker's control endpoint is unreachable
- **THEN** the play turn completes normally and the failure is logged at warning level
- **AND** the next play retries the EQ application

### Requirement: EQ is controlled over the speaker's local HTTP API

The orchestrator SHALL control the EQ over the speaker's LinkPlay HTTP API on the
local LAN by issuing `EQOn` followed by `EQLoad:<preset>` to `/httpapi.asp`. It SHALL
prefer HTTPS and accept the speaker's self-signed certificate, falling back to HTTP
if HTTPS does not connect, and SHALL reuse whichever scheme answered `EQOn` for the
`EQLoad`. Preset names SHALL be URL-encoded (they may contain spaces and `&`). These
calls SHALL go directly to the LAN address and SHALL NOT be routed through the VPN.
`EQOn` SHALL be sent on every play so the EQ re-arms after a speaker
power-cycle (the speaker ships with EQ globally off, where a loaded preset has no
effect).

#### Scenario: Applying a profile enables EQ then loads the preset

- **WHEN** a play applies the speech profile
- **THEN** the orchestrator sends `EQOn` and then `EQLoad:Spoken Word` to the speaker's `/httpapi.asp`

#### Scenario: HTTPS is preferred with HTTP fallback

- **WHEN** the speaker serves its control API over HTTPS with a self-signed certificate
- **THEN** the orchestrator connects over HTTPS, accepts the certificate, and does not fall back to HTTP

### Requirement: Content-aware EQ is configurable and off by default

The feature SHALL be disabled by default and SHALL activate only when both enabled
and a speaker host is configured. The enable flag, speaker host, the music and speech
preset names, and the request timeout SHALL be configurable per host via environment
variables. The configured preset names SHALL be sent verbatim so an operator can
match the exact names the speaker exposes.

#### Scenario: Disabled or host-less configuration is a no-op

- **WHEN** the feature is disabled, or enabled but no speaker host is configured
- **THEN** no EQ command is sent on any play and playback is unaffected

#### Scenario: Configured presets are used verbatim

- **WHEN** the music and speech presets are configured to specific names
- **THEN** a music play loads the configured music preset name and a speech play loads the configured speech preset name

### Requirement: A persistently unreachable speaker is surfaced on orchestrator health

The orchestrator SHALL count consecutive failed EQ applies against the speaker and reset the count on a successful apply. Applies that are skipped — EQ disabled, or the active zone does not use the speaker — are not attempts and SHALL NOT change the count. When the count reaches a configurable threshold (`RADIOBOX_A10_UNREACHABLE_PLAYS`, default 3, minimum 1) the orchestrator SHALL log exactly one warning naming the count, SHALL stay quiet (debug level) for further failures until a success resets the count, and SHALL log one informational line when a marked outage ends. The per-attempt warning required by "EQ switching is best-effort and never affects playback" is unchanged and additional.

The orchestrator `GET /health` response SHALL carry an `a10` block with `reachable` (false once the threshold is reached), `consecutive_failures`, `last_ok_at` (RFC3339 of the last successful apply, null if none since boot) and `last_error` (the most recent failure reason, null after a success). Before any attempt since boot the block SHALL read `reachable: true` with `consecutive_failures: 0` — unknown is not unreachable. The block SHALL NOT change the overall health status or the HTTP status code: the speaker is a best-effort device.

#### Scenario: Three consecutive failures mark the speaker unreachable with one warning

- **WHEN** the speaker's control endpoint fails on three consecutive plays
- **THEN** `/health.a10.reachable` is `false`, `consecutive_failures` is 3 and `last_error` names the failure
- **AND** exactly one "A10 unreachable for 3 consecutive plays" warning was logged
- **AND** a fourth failure logs no further warning
- **AND** `/health` still returns HTTP 200 with its overall status unchanged

#### Scenario: A successful apply resets the signal

- **WHEN** the speaker answers `EQOn` and `EQLoad` on the next play after being marked unreachable
- **THEN** `/health.a10.reachable` is `true`, `consecutive_failures` is 0, `last_ok_at` is set and `last_error` is null
- **AND** one informational "reachable again" line is logged

#### Scenario: A skipped apply is not evidence

- **WHEN** the active zone is the living room (the speaker is silent) or EQ is disabled
- **THEN** no command is sent to the speaker and `consecutive_failures` is unchanged

#### Scenario: Before the first attempt the speaker reads as reachable

- **WHEN** `/health` is requested before any EQ apply since boot
- **THEN** `a10` reads `reachable: true, consecutive_failures: 0, last_ok_at: null, last_error: null`
