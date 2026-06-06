# provider-named-resume Specification

## Purpose
TBD - created by archiving change provider-named-resume. Update Purpose after archive.
## Requirements
### Requirement: Provider-named resume commands are recognised deterministically

The orchestrator's `playback-control` skill SHALL claim provider-named resume utterances via anchored regex BEFORE the `bbc` and `spotify` skills, so they never fall through to a content-play tool. The following normalised utterances SHALL claim:

- `resume the bbc`, `resume bbc`, `resume the radio`, `resume radio` → resume target provider `Bbc`
- `resume spotify` → resume target provider `Spotify`

The bare verb `resume` SHALL be unchanged and continue to route by `current_provider`. Matching SHALL be case-insensitive and tolerate the wake-phrase / `jarvis` lead strip already applied to other playback verbs.

#### Scenario: "resume spotify" is claimed by playback-control, not SpotifySkill

- **WHEN** the user utters "resume spotify"
- **THEN** the `playback-control` skill claims the utterance with a `ResumeProvider(Spotify)` action
- **AND** the `play_spotify` tool is NOT invoked

#### Scenario: BBC resume phrasings claim

- **WHEN** the user utters any of "resume the bbc", "resume bbc", "resume the radio", "resume radio"
- **THEN** the `playback-control` skill claims it with a `ResumeProvider(Bbc)` action

#### Scenario: Bare resume is not a provider-named resume

- **WHEN** the user utters the bare verb "resume"
- **THEN** the action is the existing `Resume` (routed by `current_provider`), NOT `ResumeProvider`

#### Scenario: jarvis-prefixed provider resume claims

- **WHEN** the user utters "jarvis resume the bbc"
- **THEN** the `playback-control` skill claims it with a `ResumeProvider(Bbc)` action

### Requirement: Per-provider playback memory

The orchestrator SHALL maintain two in-memory, non-persisted fields in shared application state: `last_bbc` and `last_spotify`. Each SHALL be `None` at boot and set on the success path of the corresponding provider's play dispatch. `last_bbc` SHALL hold the content kind (`Live` or `OnDemand`), the station id / programme title, and a position cursor. `last_spotify` SHALL hold the context URI, kind, name, and a position (`position_ms`). A `None` value means that provider has not played this session and is the sole basis for the "nothing playing" decision. The fields SHALL NOT be persisted across container restarts.

#### Scenario: Successful BBC play records last_bbc

- **WHEN** a BBC live-station or on-demand play succeeds
- **THEN** `last_bbc` is set with the kind, station/title, and cursor of that playback

#### Scenario: Successful Spotify play records last_spotify

- **WHEN** a `play_spotify` dispatch succeeds
- **THEN** `last_spotify` is set with the context URI, kind, name, and position

#### Scenario: No prior play leaves memory empty

- **WHEN** the orchestrator has just booted and no provider has played
- **THEN** both `last_bbc` and `last_spotify` are `None`

### Requirement: Provider-named resume resolves the resume target

For a `ResumeProvider(P)` action the orchestrator SHALL:

1. If provider `P`'s underlying session is still warm — for BBC the resolver `/state` is `paused` or `playing`; for Spotify a `resume()` call does not return `NoActiveSession` — resume it in place WITHOUT re-resolving, preserving the existing position.
2. Otherwise, if `last_P` is set, re-resolve from `last_P` (BBC via resolver `/play`; Spotify via `play_context`) and SHALL then seek to the stored cursor so the resume lands where the user left off. BBC live content rejoins live when no cursor is stored.
3. Otherwise (`last_P` is `None`), the action SHALL fail with a provider-specific spoken error and SHALL NOT start playback.

On success (paths 1 and 2) the orchestrator SHALL set `current_provider = P` and mark the provider as playing so the wake/listen duck does not implicitly resume the other provider. The outgoing provider needs no explicit pause on the voice path (the wake/listen duck already paused it); on the MCP / text path the orchestrator SHALL defensively pause the other provider before resuming `P`.

#### Scenario: Warm BBC session resumes in place

- **WHEN** the user utters "resume the bbc"
- **AND** the resolver `/state` reports `paused`
- **THEN** the orchestrator calls resolver unpause and does NOT re-resolve
- **AND** the playback position is preserved
- **AND** `current_provider` is set to `Provider::Bbc`

#### Scenario: Cold BBC session replays from memory and seeks to cursor

- **WHEN** the user utters "resume the bbc"
- **AND** the resolver `/state` reports `idle` but `last_bbc` holds an on-demand programme with a cursor
- **THEN** the orchestrator re-resolves that programme via resolver `/play`
- **AND** seeks to the stored cursor
- **AND** `current_provider` is set to `Provider::Bbc`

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

- Live radio resumed with a position cursor → "Resuming \<station\> from \<broadcast clock-time of the cursor\>" (e.g. "Resuming BBC Radio 4 from four forty-four pm"). The clock-time SHALL be the broadcast time corresponding to the resumed audio position, rendered as spoken words.
- On-demand programme or podcast → "Resuming \<title\>" (e.g. "Resuming The Food Programme").
- Live radio resumed with no cursor (at live edge) → "Resuming \<station\>" (e.g. "Resuming Radio 4").

#### Scenario: Live radio with cursor announces broadcast time

- **WHEN** a "resume the bbc" resolves to live radio whose cursor maps to 16:44 broadcast time
- **THEN** the confirmation is "Resuming BBC Radio 4 from four forty-four pm"

#### Scenario: On-demand programme announces title only

- **WHEN** a resume resolves to an on-demand programme titled "The Food Programme"
- **THEN** the confirmation is "Resuming The Food Programme"

#### Scenario: Live radio at live edge announces station only

- **WHEN** a "resume the bbc" resolves to live radio with no stored cursor
- **THEN** the confirmation is "Resuming Radio 4"

