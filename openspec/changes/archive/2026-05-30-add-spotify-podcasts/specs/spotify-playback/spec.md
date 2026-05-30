## MODIFIED Requirements

### Requirement: Voice-initiated Spotify track, album, artist, and playlist playback

The orchestrator SHALL accept voice utterances of the form "play \<query\> on Spotify" (and natural variants) and respond by playing a Spotify track, album, artist, playlist, or show (podcast) whose metadata best matches the user's intent, on the household's kitchen-paired Spotify Connect receiver. The scoped LLM call SHALL extract structured fields (`track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`) from the utterance and pass them to the search builder. The search builder SHALL construct a Spotify Web API query using the field-filter syntax (`track:`, `album:`, `artist:`, `genre:`, `year:` — and a freeform `q=<X>` for `playlist` and `show`) and SHALL select `type=` to match the dominant field. When the LLM emits no structured fields, the search SHALL fall back to a freeform query against `type=artist,album,playlist` using the previous heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist). The `show` field SHALL NOT participate in the no-fields fallback; show resolution requires an explicit marker.

When the utterance contains an explicit type-marker noun adjacent to the target name — i.e. `the track <X>` / `<X> track`, `the album <X>` / `<X> album`, `the playlist <X>` / `<X> playlist`, or `the podcast <X>` / `<X> podcast` (and the `the <X> <marker>` variant of any of these) — the scoped LLM SHALL set the matching structured field deterministically (`track`, `album`, `playlist`, or `show` respectively) regardless of lexical-cue guessing. The marker noun itself SHALL be stripped from the field value. When a `by <Y>` clause is also present and the marker is `track` or `album`, `artist` SHALL be set from `Y`. The `by <Y>` clause SHALL NOT apply when the marker is `podcast` — podcast names are passed through to Spotify's search verbatim, including any trailing host or descriptor clause.

The same explicit-marker rule SHALL apply on the aggregator (ASR-degraded safety-net) path so the routing is identical regardless of whether the utterance was claimed by the regex-claim path or dispatched via the aggregator tool union. This parity covers all four marker nouns (`track`, `album`, `playlist`, `podcast`).

Utterances that include an explicit type-marker noun (`track`, `album`, `playlist`, `podcast`) SHALL claim the Spotify skill even when the literal word `spotify` is absent — the claim regex `\b(spotify|album|track|artist|playlist|podcast)\b` covers this surface and SHALL NOT be narrowed. The words `show` and `episode` SHALL NOT appear in the claim regex (`show` false-matches imperative utterances like "show me the weather"; `episode` has no useful surface without specific-episode-lookup support).

#### Scenario: User asks to play a track "by" a specific artist

- **WHEN** the user utters "play running up that hill by placebo on Spotify"
- **THEN** the scoped LLM emits `play_spotify(track = "running up that hill", artist = "placebo")`
- **AND** the orchestrator issues `GET /v1/search?type=track&q=track:%22running%20up%20that%20hill%22%20artist:placebo`
- **AND** picks the top track from the response
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:track:<id>"]}` and the librespot device's id
- **AND** the librespot container begins streaming the chosen track via ALSA

#### Scenario: User asks to play an album "by" a specific artist

- **WHEN** the user utters "play the white album by the beatles on Spotify"
- **THEN** the scoped LLM emits `play_spotify(album = "white album", artist = "the beatles")`
- **AND** the orchestrator issues `GET /v1/search?type=album&q=album:%22white%20album%22%20artist:beatles`
- **AND** picks the top album from the response
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:album:<id>"}` and the librespot device's id

#### Scenario: User asks to play a named playlist

- **WHEN** the user utters "play release radar on Spotify"
- **THEN** the scoped LLM emits `play_spotify(playlist = "release radar")`
- **AND** the orchestrator issues `GET /v1/search?type=playlist&q=release%20radar`
- **AND** picks the top playlist owned by `spotify` (else the top playlist by any owner)
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:playlist:<id>"}` and the librespot device's id

#### Scenario: User asks to play an artist

- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** the scoped LLM emits `play_spotify(artist = "the Beatles")`
- **AND** the orchestrator searches `type=artist,album,playlist&q=the%20Beatles`
- **AND** applies the fallback heuristic (artist exact-match wins)
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:artist:<id>"}` and the librespot device's id
- **AND** Spotify plays the artist's top tracks in popularity order
- **AND** no spoken confirmation is produced (the music itself is the ack)

#### Scenario: User asks to play a genre or mood

- **WHEN** the user utters "put on some jazz from the 60s on Spotify"
- **THEN** the scoped LLM emits `play_spotify(genre = "jazz", year = "1960-1969")`
- **AND** the orchestrator issues `GET /v1/search?type=track,album&q=genre:jazz%20year:1960-1969`
- **AND** picks the top album from the response (else the top track if no album)
- **AND** plays the chosen context on the librespot device

#### Scenario: Scoped LLM emits no structured fields — fallback to freeform query

- **WHEN** the user utters "play that obscure thing on Spotify"
- **AND** the scoped LLM emits `play_spotify(query = "that obscure thing")` with no other fields
- **THEN** the orchestrator issues `GET /v1/search?type=artist,album,playlist&q=that%20obscure%20thing`
- **AND** applies the legacy heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist)
- **AND** the no-fields fallback SHALL NOT include `type=show`
- **AND** plays the picked context on the librespot device

#### Scenario: No matching content for a Spotify query

- **WHEN** the user utters "play something obscure that does not exist on Spotify"
- **AND** the Spotify search returns zero results for the chosen `type=`
- **THEN** the orchestrator does NOT start playback
- **AND** the orchestrator returns a spoken response: "I couldn't find anything for \<query\>."

#### Scenario: Explicit album marker — "play the X album on Spotify"

- **WHEN** the user utters "Hey jarvis play the Sam's Town Album on Spotify"
- **THEN** the scoped LLM emits `play_spotify(album = "Sam's Town")` with the wake phrase and the marker noun `Album` stripped
- **AND** the orchestrator issues `GET /v1/search?type=album&q=album:%22Sam%27s%20Town%22`
- **AND** picks the top album from the response
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:album:<id>"}` and the librespot device's id

#### Scenario: Explicit playlist marker — "play the X playlist on Spotify"

- **WHEN** the user utters "play the 'best of the Killers' playlist on Spotify"
- **THEN** the scoped LLM emits `play_spotify(playlist = "best of the Killers")` with the marker noun `playlist` stripped
- **AND** the orchestrator issues `GET /v1/search?type=playlist&q=best%20of%20the%20Killers`
- **AND** picks the top playlist owned by `spotify` (else the top playlist by any owner)
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:playlist:<id>"}` and the librespot device's id

#### Scenario: Explicit track marker without the word "spotify"

- **WHEN** the user utters "play the track Wet Dream by Wet Leg" (no word `spotify` in the utterance)
- **THEN** the claim regex still claims the Spotify skill on the `track` keyword
- **AND** the scoped LLM emits `play_spotify(track = "Wet Dream", artist = "Wet Leg")` with the marker noun `track` stripped from the field value
- **AND** the orchestrator issues `GET /v1/search?type=track&q=track:%22Wet%20Dream%22%20artist:%22Wet%20Leg%22`
- **AND** picks the top track from the response
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:track:<id>"]}` and the librespot device's id

#### Scenario: Explicit podcast marker — "play the podcast X"

- **WHEN** the user utters "play the podcast Hard Fork" (no word `spotify` in the utterance)
- **THEN** the claim regex claims the Spotify skill on the `podcast` keyword
- **AND** the scoped LLM emits `play_spotify(show = "Hard Fork")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Hard%20Fork`
- **AND** picks the top show from the response
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}` and the librespot device's id

#### Scenario: Explicit podcast marker — "play the X podcast"

- **WHEN** the user utters "play the Hard Fork podcast"
- **THEN** the scoped LLM emits `play_spotify(show = "Hard Fork")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Hard%20Fork`
- **AND** picks the top show from the response
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}` and the librespot device's id

#### Scenario: Explicit podcast marker — "X podcast"

- **WHEN** the user utters "play Pivot podcast on Spotify"
- **THEN** the scoped LLM emits `play_spotify(show = "Pivot")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Pivot`
- **AND** picks the top show from the response
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`

#### Scenario: Show marker requires the podcast keyword — bare "play X on spotify" routes to music

- **WHEN** the user utters "play pivot on spotify" with no `podcast` marker
- **THEN** the scoped LLM SHALL NOT set the `show` field
- **AND** the orchestrator SHALL route via the existing music cascade (`type=artist,album,playlist`)
- **AND** SHALL NOT issue any `type=show` request on this utterance

#### Scenario: Explicit-marker rule applies on the aggregator (ASR-degraded) path

- **WHEN** the orchestrator's aggregator runs on a degraded-ASR turn whose tool-call surface includes `play_spotify`
- **AND** the LLM is presented with the utterance "play the album Sam's Town"
- **THEN** the LLM emits `play_spotify(album = "Sam's Town")` (NOT `play_spotify(track = ..., artist = ...)` or `play_audio(...)`)
- **AND** `dispatch_play_spotify` reads the `album` field and follows the same `search_structured` → `play_context` path as the regex-claimed primary path

#### Scenario: Podcast marker rule applies on the aggregator (ASR-degraded) path

- **WHEN** the orchestrator's aggregator runs on a degraded-ASR turn whose tool-call surface includes `play_spotify`
- **AND** the LLM is presented with the utterance "play the podcast Hard Fork"
- **THEN** the LLM emits `play_spotify(show = "Hard Fork")` (NOT `play_audio(name = "Hard Fork")`)
- **AND** `dispatch_play_spotify` reads the `show` field and follows the same `search_structured` → `play_context` path as the regex-claimed primary path

## ADDED Requirements

### Requirement: Spotify show playback dispatches via show context URI for Connect-side resume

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

### Requirement: Podcast marker forces Spotify routing without BBC cross-check

When the user utterance includes the `podcast` marker noun adjacent to the target name (or any of the marker patterns listed in the modified "Voice-initiated Spotify track, album, artist, playlist, and show playback" requirement), the orchestrator SHALL route to `play_spotify` and SHALL NOT consult the BBC resolver's `podcasts.yaml` tier1 catalog as a routing fallback. The marker noun `podcast` is treated as a behavioural signal (the user wants Spotify's resume semantics) rather than a provider tag. If Spotify's `type=show` search returns zero results, the orchestrator SHALL surface the existing zero-result spoken response ("I couldn't find anything for \<query\>") and SHALL NOT silently reroute the request to the BBC `play_audio` path.

#### Scenario: Show name overlapping BBC tier1 catalog routes Spotify when marker present

- **WHEN** the user utters "play in our time podcast"
- **AND** `b006qykl` (In Our Time) is present in `resolver/podcasts.yaml`
- **THEN** the orchestrator routes to `play_spotify(show = "in our time")`
- **AND** the orchestrator SHALL NOT call the resolver's `/play` endpoint with `kind: "audio"`
- **AND** the orchestrator SHALL NOT consult `podcasts.yaml`
- **AND** playback proceeds via the Spotify Connect device

#### Scenario: Zero Spotify search results does not fall back to BBC

- **WHEN** the user utters "play the foobar podcast"
- **AND** `GET /v1/search?type=show&q=foobar` returns zero shows
- **THEN** the orchestrator SHALL surface the spoken response: "I couldn't find anything for \<query\>."
- **AND** SHALL NOT route the request to `play_audio`
- **AND** SHALL NOT consult `resolver/podcasts.yaml`

#### Scenario: Unmarkered show name continues to route to BBC

- **WHEN** the user utters "play in our time" (no `podcast` marker, no "on spotify")
- **THEN** the orchestrator SHALL route via the existing aggregator path
- **AND** the LLM SHALL select `play_audio` for the BBC tier1 catalog hit
- **AND** the Spotify skill SHALL NOT claim or dispatch this utterance
