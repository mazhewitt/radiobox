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

The orchestrator SHALL maintain two in-memory, non-persisted fields in shared application state: `last_bbc` and `last_spotify`. Each SHALL be `None` at boot and set on the success path of the corresponding provider's play dispatch. `last_bbc` SHALL hold the content kind (`Live` or `OnDemand`), the station id (live) or the programme title and episode pid (on-demand). It SHALL NOT hold a playback position: the resolver's per-episode memory (see the `episode-navigation` capability) is the only record of where an on-demand episode was left. `last_spotify` SHALL hold the context URI, kind, name, and an optional position (`position_ms`), which a successful play leaves unset. A `None` value means that provider has not played this session and is the sole basis for the "nothing playing" decision. The fields SHALL NOT be persisted across container restarts.

#### Scenario: Successful BBC play records last_bbc

- **WHEN** a BBC live-station or on-demand play succeeds
- **THEN** `last_bbc` is set with the kind and the station id, or the title and episode pid, of that playback
- **AND** no position is recorded on the orchestrator side

#### Scenario: Successful Spotify play records last_spotify

- **WHEN** a `play_spotify` dispatch succeeds
- **THEN** `last_spotify` is set with the context URI, kind and name
- **AND** its `position_ms` is left unset: a warm Connect resume keeps its own position, and a cold replay with no stored position restarts the context

#### Scenario: No prior play leaves memory empty

- **WHEN** the orchestrator has just booted and no provider has played
- **THEN** both `last_bbc` and `last_spotify` are `None`

### Requirement: Provider-named resume resolves the resume target

For a `ResumeProvider(P)` action the orchestrator SHALL resolve the target as follows.

**BBC live radio** SHALL ALWAYS rejoin the live edge with a fresh resolve (resolver `/play`, content type live radio) — it SHALL NOT warm-unpause. A paused live HLS stream sits behind the live edge on the sliding-window master URL; unpausing resumes a position that has fallen out of the window, so it plays briefly then EOFs to silence (and a subsequent "back to live" cannot recover it). A fresh resolve starts a sustainable stream at the live edge.

**BBC on-demand** and **Spotify**:

1. If provider `P`'s underlying session is still warm — for BBC on-demand the resolver `/state` is `paused` or `playing`; for Spotify a `resume()` call does not return `NoActiveSession` — resume it in place WITHOUT re-resolving, preserving the existing position. (On-demand streams are seekable, so resuming the exact position is reliable.)
2. Otherwise, if `last_P` is set, re-resolve from `last_P`. For BBC on-demand this SHALL replay the exact episode by `episode_pid` (resolver `/play/chosen`) — never a title re-resolve that could land on a newer episode — and SHALL then seek to the resolver's `resume_from_s` for that episode when it has one. For Spotify, re-play via `play_context` and seek to the stored `position_ms` when one is stored; with none, the context restarts.
3. Otherwise (`last_P` is `None`), the action SHALL fail with a provider-specific spoken error and SHALL NOT start playback.

On any successful resume the orchestrator SHALL set `current_provider = P` and mark the provider as playing so the wake/listen duck does not implicitly resume the other provider. The outgoing provider needs no explicit pause on the voice path (the wake/listen duck already paused it); on the MCP / `/say` text path — which has no listen-window duck — the orchestrator SHALL defensively pause the other provider before resuming `P` (only once the named provider is confirmed resumable, so a "nothing playing" resume does not stop the other provider).

#### Scenario: BBC live resume rejoins the live edge

- **WHEN** the user utters "resume the bbc" (or "resume the radio") and `last_bbc` holds a live station
- **THEN** the orchestrator re-resolves the live station via resolver `/play` and does NOT call unpause
- **AND** playback rejoins the live edge
- **AND** `current_provider` is set to `Provider::Bbc`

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

- Live radio (always rejoined at the live edge) → "Resuming \<station\>" (e.g. "Resuming Radio 4").
- On-demand programme or podcast → "Resuming \<title\>" (e.g. "Resuming The Food Programme").

> Note: a broadcast clock-time phrasing for resuming *behind* live ("Resuming BBC Radio 4 from four forty-four pm") is deferred — it requires DVR/shim playback of the paused position, which the master live URL cannot sustain. Until then, live resume rejoins the live edge with station-only confirmation.

#### Scenario: Live radio announces station only

- **WHEN** a "resume the bbc" rejoins the live edge for BBC Radio 4
- **THEN** the confirmation is "Resuming Radio 4"

#### Scenario: On-demand programme announces title only

- **WHEN** a resume resolves to an on-demand programme titled "The Food Programme"
- **THEN** the confirmation is "Resuming The Food Programme"
