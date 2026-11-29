## ADDED Requirements

### Requirement: A voice skip on Spotify ends with Spotify playing

After a successful voice `playback_control` `next` or `previous` on Spotify, the orchestrator SHALL resume Spotify via `PUT /v1/me/player/play` (no body), sent after the skip call, and SHALL record `PlaybackIntent` `Playing` before resuming, so the end of the listen window sends no second resume. This applies whether the wake paused Spotify (`ListenDucked`) or the user had stopped it (`UserStopped`). The resume SHALL be gated on the turn's epoch: when a newer wake has superseded the turn, the skip SHALL send no resume and SHALL leave the intent unchanged, and the newer wake's window owes the resume. A failed skip resumes nothing. A skip on the BBC is unchanged.

#### Scenario: A skip resumes playback that the wake paused

- **WHEN** Spotify is playing AND a wake pauses it (`PlaybackIntent` `ListenDucked`) AND the user says "next" (or "previous") AND the Spotify `next` (or `previous`) call succeeds
- **THEN** the orchestrator sends exactly one `PUT /v1/me/player/play`, after `POST /v1/me/player/next` (or `/previous`)
- **AND** the end of the listen window sends no further resume
- **AND** `PlaybackIntent` is `Playing`

#### Scenario: A skip superseded by a new wake does not resume

- **WHEN** a voice skip on Spotify is in flight AND a newer wake begins before the skip returns
- **THEN** the superseded turn sends no `PUT /v1/me/player/play`
- **AND** `PlaybackIntent` stays `ListenDucked` for the newer wake
- **AND** the newer wake's window end sends the one resume

#### Scenario: A skip after stop starts playback

- **WHEN** the user has stopped Spotify (`PlaybackIntent` `UserStopped`) AND then says "next" AND the Spotify `next` call succeeds
- **THEN** the orchestrator sends one `PUT /v1/me/player/play` after `POST /v1/me/player/next`
- **AND** `PlaybackIntent` is `Playing`
