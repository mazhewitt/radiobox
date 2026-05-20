## MODIFIED Requirements

### Requirement: Voice-initiated Spotify track, album, artist, and playlist playback

The orchestrator SHALL accept voice utterances of the form "play \<query\> on Spotify" (and natural variants) and respond by playing a Spotify track, album, artist, or playlist whose metadata best matches the user's intent, on the household's kitchen-paired Spotify Connect receiver. The scoped LLM call SHALL extract structured fields (`track`, `album`, `artist`, `playlist`, `genre`, `year`) from the utterance and pass them to the search builder. The search builder SHALL construct a Spotify Web API query using the field-filter syntax (`track:`, `album:`, `artist:`, `genre:`, `year:`) and SHALL select `type=` to match the dominant field. When the LLM emits no structured fields, the search SHALL fall back to a freeform query against `type=artist,album,playlist` using the previous heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist).

When the utterance contains an explicit type-marker noun adjacent to the target name — i.e. `the track <X>` / `<X> track`, `the album <X>` / `<X> album`, or `the playlist <X>` / `<X> playlist` — the scoped LLM SHALL set the matching structured field deterministically (`track`, `album`, or `playlist` respectively) regardless of lexical-cue guessing. The marker noun itself SHALL be stripped from the field value. When a `by <Y>` clause is also present, `artist` SHALL be set from `Y`.

The same explicit-marker rule SHALL apply on the aggregator (ASR-degraded safety-net) path so the routing is identical regardless of whether the utterance was claimed by the regex-claim path or dispatched via the aggregator tool union.

Utterances that include an explicit type-marker noun (`track`, `album`, `playlist`) SHALL claim the Spotify skill even when the literal word `spotify` is absent — the existing claim regex (`\b(spotify|album|track|artist|playlist)\b`) already covers this surface and SHALL NOT be narrowed.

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

#### Scenario: Explicit-marker rule applies on the aggregator (ASR-degraded) path

- **WHEN** the orchestrator's aggregator runs on a degraded-ASR turn whose tool-call surface includes `play_spotify`
- **AND** the LLM is presented with the utterance "play the album Sam's Town"
- **THEN** the LLM emits `play_spotify(album = "Sam's Town")` (NOT `play_spotify(track = ..., artist = ...)` or `play_audio(...)`)
- **AND** `dispatch_play_spotify` reads the `album` field and follows the same `search_structured` → `play_context` path as the regex-claimed primary path
