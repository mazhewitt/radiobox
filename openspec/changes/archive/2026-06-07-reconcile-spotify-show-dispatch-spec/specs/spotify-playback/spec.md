## REMOVED Requirements

### Requirement: Spotify show playback dispatches via show context URI for Connect-side resume

**Reason for removal:** This requirement contradicts the shipped behaviour. The
default show play fetches the latest episode via `GET /v1/shows/{id}/episodes`
and dispatches `{"uris": ["spotify:episode:<id>"]}` (see the "Voice-initiated
Spotify track, album, artist, and playlist playback" and "Spotify episode
selector by position and relative date" requirements). Show-context dispatch
survives only as the lookup-failure fallback, which those requirements already
cover. The Connect-side-resume model described here is no longer used.

When the search resolves to a Spotify show, the orchestrator SHALL play it by issuing `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}` on the resolved `device_id` of the named librespot device. The orchestrator SHALL NOT fetch the show's episode list to construct a `spotify:episode:<id>` URI. Spotify Connect's server-side behaviour SHALL handle episode selection: the most recent episode SHALL play when the kitchen account has no prior history for the show, and the last-listened episode SHALL resume at its last-recorded position when history exists. The orchestrator SHALL NOT call the `/v1/shows/{id}/episodes` endpoint, SHALL NOT call `/v1/me/episodes`, and SHALL NOT read any `resume_point` field. No `user-read-playback-position` scope SHALL be added to the auth bootstrap.

#### Scenario: Show context URI plays without an episode lookup

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork")`
- **AND** the `type=show` search returns one or more shows
- **AND** the top show has Spotify URI `spotify:show:5L9aXxRO2X3iSJjvgFhEsa`
- **THEN** the orchestrator SHALL issue `PUT /v1/me/player` with `{"device_ids": ["<resolved>"], "play": false}`
- **AND** SHALL issue `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:5L9aXxRO2X3iSJjvgFhEsa"}` against the same `device_id`
- **AND** SHALL NOT issue any request to `/v1/shows/5L9aXxRO2X3iSJjvgFhEsa/episodes`
- **AND** SHALL NOT issue any request to `/v1/me/episodes`

#### Scenario: First listen on the kitchen account starts the most recent episode

- **GIVEN** the kitchen Spotify account has never played any episode of the requested show
- **WHEN** the orchestrator dispatches a show context as above
- **THEN** Spotify Connect SHALL begin playback of the most recent episode of the show on the Radiobox device
- **AND** no orchestrator-side logic SHALL be required to select that episode

#### Scenario: Resume picks up at the last-recorded position

- **GIVEN** the kitchen Spotify account previously played the show "Hard Fork" and paused 14:32 into an episode that has not been completed
- **WHEN** the orchestrator dispatches the show context for "Hard Fork"
- **THEN** Spotify Connect SHALL resume that same episode at 14:32 on the Radiobox device
- **AND** no orchestrator-side state SHALL be persisted to support this resume

#### Scenario: Episode auto-advance after completion

- **GIVEN** the kitchen Spotify account has fully completed the most recent episode of a show
- **WHEN** the orchestrator dispatches the show context
- **THEN** Spotify Connect SHALL begin playback of the next unplayed episode (typically the next-most-recent unfinished episode in the show's release order)
