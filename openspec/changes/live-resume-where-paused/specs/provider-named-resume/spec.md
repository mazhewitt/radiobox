# provider-named-resume spec delta: live radio resumes where it was paused

## MODIFIED Requirements

### Requirement: Provider-named resume resolves the resume target

For a `ResumeProvider(P)` action the orchestrator SHALL resolve the target as follows.

**BBC live radio** SHALL resume where it was paused, and at the live edge after a stop:

1. If `current_provider` is `Bbc` (nothing else has played since the radio) and the resolver `/state` is `paused`, the orchestrator SHALL unpause it in place (resolver `/unpause`) WITHOUT re-resolving. A paused mpv keeps buffering the live stream, so playback continues from the paused position and stays that far behind live until the user asks for "back to live" (see the `live-radio` capability). (Measured on mpv 0.40 against the real master URL, 2026-11-10: a 75 s pause resumed in place and played on. A pause longer than mpv's buffer, about an hour, plays what was buffered and then moves to live.)
2. If that unpause does not leave the resolver `playing` or `paused` (a stall episode's held respawn answers `loading`; a dead mpv answers `idle`), or the `/state` read or the unpause fails, the orchestrator SHALL fall back to step 3.
3. Otherwise (`stopped`, `idle`, `error`, or anything else not `paused`; or `current_provider` is `Spotify`) it SHALL rejoin the live edge with a fresh resolve (resolver `/play`, content type live radio). Switching to Spotify leaves the radio paused by that turn's wake, not by the user, and buffering ever since; a switch is not a pause, and an unpause there would replay the radio from the moment Spotify started.

The same rule SHALL apply to the bare `resume` verb when `current_provider` is `Bbc` and `last_bbc` holds a live station.

**BBC on-demand** and **Spotify**:

1. If provider `P`'s underlying session is still warm — for BBC on-demand the resolver `/state` is `paused` or `playing`; for Spotify a `resume()` call does not return `NoActiveSession` — resume it in place WITHOUT re-resolving, preserving the existing position. (On-demand streams are seekable, so resuming the exact position is reliable.)
2. Otherwise, if `last_P` is set, re-resolve from `last_P`. For BBC on-demand this SHALL replay the exact episode by `episode_pid` (resolver `/play/chosen`) — never a title re-resolve that could land on a newer episode — and SHALL then seek to the resolver's `resume_from_s` for that episode when it has one. For Spotify, re-play via `play_context` and seek to the stored `position_ms`.
3. Otherwise (`last_P` is `None`), the action SHALL fail with a provider-specific spoken error and SHALL NOT start playback.

On any successful resume the orchestrator SHALL set `current_provider = P` and mark the provider as playing so the wake/listen duck does not implicitly resume the other provider. The outgoing provider needs no explicit pause on the voice path (the wake/listen duck already paused it); on the MCP / `/say` text path — which has no listen-window duck — the orchestrator SHALL defensively pause the other provider before resuming `P` (only once the named provider is confirmed resumable, so a "nothing playing" resume does not stop the other provider).

#### Scenario: BBC live resume after a pause continues where it was paused

- **WHEN** the user utters "resume" or "resume the bbc" (or "resume the radio") and `last_bbc` holds a live station
- **AND** `current_provider` is `Bbc` and the resolver `/state` reports `paused`
- **THEN** the orchestrator calls resolver unpause and does NOT re-resolve
- **AND** playback continues from the paused position, behind live by the length of the pause
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: BBC live resume after a stop rejoins the live edge

- **WHEN** the user utters "resume" or "resume the bbc" and `last_bbc` holds a live station
- **AND** the resolver `/state` reports `stopped` or `idle`
- **THEN** the orchestrator re-resolves the live station via resolver `/play` and does NOT call unpause
- **AND** playback rejoins the live edge
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: BBC live resume after Spotify took over rejoins the live edge

- **WHEN** live radio was playing, the user started Spotify (leaving the resolver `paused`), and later utters "resume the bbc"
- **THEN** the orchestrator re-resolves the live station via resolver `/play` and does NOT call unpause
- **AND** playback rejoins the live edge
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: BBC live resume falls back to the live edge when the unpause does not play

- **WHEN** the user utters "resume" and `last_bbc` holds a live station
- **AND** the resolver `/state` reports `paused`
- **AND** the resolver's unpause answers `loading`, `idle` or `error`, or the `/state` read or the unpause itself fails
- **THEN** the orchestrator re-resolves the live station via resolver `/play`
- **AND** playback rejoins the live edge

#### Scenario: Warm BBC on-demand session resumes in place

- **WHEN** the user utters "resume the bbc"
- **AND** `last_bbc` holds an on-demand programme and the resolver `/state` reports `paused`
- **THEN** the orchestrator calls resolver unpause and does NOT re-resolve
- **AND** the playback position is preserved
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: Cold BBC on-demand session replays from memory and seeks to cursor

- **WHEN** the user utters "resume the bbc"
- **AND** the resolver `/state` reports `idle` but `last_bbc` holds an on-demand episode pid
- **AND** the resolver's memory for that episode has `resume_from_s: 300`
- **THEN** the orchestrator replays that episode via resolver `/play/chosen` with the stored `episode_pid`
- **AND** seeks to 300 seconds
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: Cold BBC on-demand session with no resume point starts from the beginning

- **WHEN** the user utters "resume the bbc" and the resolver `/state` reports `idle`
- **AND** the resolver's memory for the stored episode has no `resume_from_s`
- **THEN** the orchestrator replays that episode from the start with no seek

#### Scenario: Warm Spotify session resumes in place

- **WHEN** the user utters "resume spotify"
- **AND** `spotify.resume()` does not return `NoActiveSession`
- **THEN** the existing context resumes at its current position
- **AND** `current_provider` is set to `Provider::Spotify`

#### Scenario: Cold Spotify session replays context and seeks

- **WHEN** the user utters "resume spotify"
- **AND** `spotify.resume()` returns `NoActiveSession` but `last_spotify` is set
- **THEN** the orchestrator re-plays the stored context and seeks to `position_ms`
- **AND** `current_provider` is set to `Provider::Spotify`

#### Scenario: BBC never played this session

- **WHEN** the user utters "resume the bbc"
- **AND** `last_bbc` is `None`
- **THEN** no playback starts
- **AND** the orchestrator speaks "there's nothing playing on the BBC right now"

#### Scenario: Spotify never played this session

- **WHEN** the user utters "resume spotify"
- **AND** `last_spotify` is `None`
- **THEN** no playback starts
- **AND** the orchestrator speaks "there's nothing playing on Spotify right now"

#### Scenario: MCP path defensively pauses the outgoing provider

- **WHEN** an MCP client requests a provider-named resume for `Bbc`
- **AND** `current_provider == Spotify`
- **THEN** the orchestrator pauses Spotify before resuming BBC

### Requirement: Title- and time-aware resume confirmation

On a successful provider-named resume the orchestrator SHALL speak a confirmation derived from the resume target:

- Live radio (resumed where it was paused, or rejoined at the live edge) → "Resuming \<station\>" (e.g. "Resuming Radio 4").
- On-demand programme or podcast → "Resuming \<title\>" (e.g. "Resuming The Food Programme").

> Note: a broadcast clock-time phrasing for resuming *behind* live ("Resuming BBC Radio 4 from four forty-four pm") is still deferred. Live resume after a pause now continues behind live, with the station-only confirmation.

#### Scenario: Live radio announces station only

- **WHEN** a "resume the bbc" resumes BBC Radio 4 (where it was paused, or at the live edge)
- **THEN** the confirmation is "Resuming Radio 4"

#### Scenario: On-demand programme announces title only

- **WHEN** a resume resolves to an on-demand programme titled "The Food Programme"
- **THEN** the confirmation is "Resuming The Food Programme"
