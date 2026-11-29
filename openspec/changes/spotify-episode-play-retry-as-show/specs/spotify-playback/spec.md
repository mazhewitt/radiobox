## MODIFIED Requirements

### Requirement: Voice-initiated Spotify track, album, artist, and playlist playback

The orchestrator SHALL accept voice utterances of the form "play \<query\> on Spotify" (and natural variants) and respond by playing a Spotify track, album, artist, playlist, or show (podcast) whose metadata best matches the user's intent, on the household's kitchen-paired Spotify Connect receiver. The scoped LLM call SHALL extract structured fields (`track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`) from the utterance and pass them to the search builder. The search builder SHALL construct a Spotify Web API query using the field-filter syntax (`track:`, `album:`, `artist:`, `genre:`, `year:` — and a freeform `q=<X>` for `playlist` and `show`) and SHALL select `type=` to match the dominant field. When a structured search (one or more of `track`/`album`/`artist`/`playlist`/`show`/`genre`/`year` set) returns zero results, the orchestrator SHALL retry the search exactly once as a free-text query — the same populated fields joined as plain words with no `field:` qualifiers and no quoting — against the SAME `type=` selection, before falling through to the zero-result response; when the free-text rendering would be identical to the structured query already sent (e.g. an artist-only, playlist-only, or freeform-`query` search, which are already bare), the retry SHALL be skipped. The free-text rendering SHALL mirror the structured builder's `show`-dominance short-circuit: when `show` is set and neither `track` nor `album` is set, the free-text query SHALL be the show name alone, with any other populated field (e.g. a stray or hallucinated `artist`) ignored — this keeps the free-text rendering identical to the structured one for every show-dominant query, so the retry is always skipped rather than ever sending a broadened `type=show` relevance search built from a garbled query that could match a different show. When the LLM emits no structured fields, the search SHALL fall back to a freeform query against `type=artist,album,playlist` using the previous heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist). The artist exact-match step SHALL consider every returned artist, not only the first: an artist whose name matches the query exactly after normalisation (lowercase, non-alphanumerics dropped) SHALL win. For an artist-only request (the `artist` field set; not a freeform `query`), when no returned artist matches exactly the orchestrator SHALL compare Double Metaphone codes (ignoring codes shorter than 2 characters) of the normalised artist field and each artist name, and pick the most popular artist whose code matches (a sound-alike), preferring the earlier Spotify rank on equal or absent popularity, before the Spotify-owned playlist step. An exact match SHALL always win over a sound-alike, however popular. A sound-alike pick SHALL play immediately, without confirmation, and the orchestrator SHALL speak "Playing \<artist name\>" using the artist's Spotify name so a wrong guess costs one "stop"; every other pick stays silent (the music itself is the ack). The `spotify search attempt` log line SHALL carry the picked name, kind and URI, whether the pick was a sound-alike, and the top returned artist's name when the artist steps did not take the pick. The `show` field SHALL NOT participate in the no-fields fallback; show resolution requires an explicit marker.

When the utterance contains an explicit type-marker noun adjacent to the target name — i.e. `the track <X>` / `<X> track`, `the album <X>` / `<X> album`, `the playlist <X>` / `<X> playlist`, or `the podcast <X>` / `<X> podcast` (and the `the <X> <marker>` variant of any of these) — the scoped LLM SHALL set the matching structured field deterministically (`track`, `album`, `playlist`, or `show` respectively) regardless of lexical-cue guessing. The marker noun itself SHALL be stripped from the field value. When a `by <Y>` clause is also present and the marker is `track` or `album`, `artist` SHALL be set from `Y`. The `by <Y>` clause SHALL NOT apply when the marker is `podcast` — podcast names are passed through to Spotify's search verbatim, including any trailing host or descriptor clause.

For show (podcast) plays, after a show resolves to `spotify:show:<id>` the orchestrator SHALL fetch the most-recent episode (`GET /v1/shows/{id}/episodes?limit=1`, position 0) and play that single episode via `{"uris": ["spotify:episode:<id>"]}` by default, rather than the show context. When the episode lookup fails or returns no episodes, the orchestrator SHALL fall back to playing the show context (`{"context_uri": "spotify:show:<id>"}`) so the play still starts. The scoped LLM SHALL strip recency filler ("latest", "newest", "the") from the `show` field, the same way it strips filler from `track` / `album` / `playlist`. A `spotify:episode:<id>` URI SHALL be dispatched with the `{"uris": [...]}` body (not `context_uri`), the same body shape used for a single track, except for the one retry of a refused play described in "Spotify Connect device is addressed by name on every play", where an episode whose show is known is sent as `{ "context_uri": "<show>", "offset": { "uri": "<episode>" } }`.

The same explicit-marker rule SHALL apply on the aggregator (ASR-degraded safety-net) path so the routing is identical regardless of whether the utterance was claimed by the regex-claim path or dispatched via the aggregator tool union. This parity covers all four marker nouns (`track`, `album`, `playlist`, `podcast`). The show → latest-episode expansion (and its fallback) SHALL also be identical on both paths.

Utterances that include an explicit type-marker noun (`track`, `album`, `playlist`, `podcast`) SHALL claim the Spotify skill even when the literal word `spotify` is absent — the claim regex `\b(spotify|album|track|artist|playlist|podcast)\b` covers this surface and SHALL NOT be narrowed. The words `show` and `episode` SHALL NOT appear in the claim regex (`show` false-matches imperative utterances like "show me the weather"; `episode` has no useful surface without specific-episode-lookup support).

When the scoped LLM emits `play_spotify` with an empty structured query AND no freeform `query` (bare "play spotify" — no extractable target), the orchestrator SHALL NOT treat this as a validation failure. Instead:

- The orchestrator SHALL attempt to resume the account's current/last Spotify session via a warm resume (`PUT /v1/me/player/play` with no body — the live Spotify Web API player-state check). On success, playback resumes, the orchestrator SHALL speak a short confirmation ("Resuming Spotify.") and SHALL flip `current_provider` to Spotify, exactly as a normal play does.
- When the warm resume reports no active session (404 → no active device / no active session), the orchestrator SHALL fall back to a cold replay of its own per-provider memory of the last content it successfully played this session (if any), using the SAME device-by-name lookup, reclaim-on-device-miss, transfer+play, and transfer-failure drift-recovery machinery the entity-ful play path uses (per the `spotify-speaker-reclaim` requirement, which is scoped to "a user-initiated `play_spotify`", not narrowed to entity-ful plays). On success this is treated identically to the warm-resume success case (spoken confirmation, provider flip). When the device lookup misses and reclaim does not restore the device within its timeout, or the transfer keeps failing after drift recovery, the orchestrator SHALL speak the same terminal error the entity-ful path would speak in the equivalent situation — this is NOT downgraded to a clarification.
- When there is neither a live resumable session NOR local per-provider memory to fall back to, the orchestrator SHALL speak the existing prompt-for-target text ("What would you like to play on Spotify?") as a **successful turn that opens a spoken clarification follow-up window**, NOT as a `Validation`-kind skill failure. The turn's outcome SHALL be recorded as a successful dispatch (not a validation/failure outcome), and no error TTS span SHALL fire for this case.
- When the Spotify Web API itself errors (5xx, transport error, etc.) while checking or resuming, the orchestrator SHALL map the error via the same error-to-spoken-text mapping used for the entity-ful play path (unchanged).
- The bare "play spotify" path SHALL NOT invoke the structured-search fallback ladder described above — it never reaches `search_structured` at all (its resume/cold-replay/clarify branches are disjoint from the search path).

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
- **AND** the orchestrator issues `GET /v1/search?type=album&q=album:%22white%20album%22%20artist:%22the%20beatles%22` (field values containing whitespace are quoted)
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

#### Scenario: A sound-alike artist plays and is named

- **WHEN** the user utters "play love cat on Spotify"
- **AND** the scoped LLM emits `play_spotify(artist = "love cat")`
- **AND** no artist in the `type=artist,album,playlist` response is named "love cat" after normalisation, but the returned artists include "Luvcat" (Double Metaphone `LFKT`, the same code as "lovecat")
- **THEN** the orchestrator picks the most popular returned artist whose code matches, here Luvcat
- **AND** issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:artist:<id>"}` without asking for confirmation
- **AND** speaks "Playing Luvcat"

#### Scenario: An exact artist match beats a sound-alike

- **WHEN** the user utters "play wren on Spotify"
- **AND** the returned artists include "Wren" (low popularity) and the sound-alike "Ren" (higher popularity)
- **THEN** the orchestrator plays the exact match "Wren", whichever position it holds among the returned artists
- **AND** no spoken confirmation is produced

#### Scenario: No exact or sound-alike artist keeps the fallback

- **WHEN** the scoped LLM emits `play_spotify(artist = "love cat")`
- **AND** no returned artist matches the query exactly or by Double Metaphone code (e.g. only "Lovecats" and "Lovecat Tribute")
- **THEN** the orchestrator continues with the Spotify-owned playlist → top album → fallback playlist steps, unchanged
- **AND** no spoken confirmation is produced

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
- **AND** the Spotify search returns zero results for the chosen `type=`, and the free-text fallback retry (when not skipped as identical) also returns zero results
- **THEN** the orchestrator does NOT start playback
- **AND** the orchestrator returns a spoken response: "I couldn't find anything for \<query\> on Spotify."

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

#### Scenario: Explicit podcast marker — "play the podcast X" plays the latest episode

- **WHEN** the user utters "play the podcast Hard Fork" (no word `spotify` in the utterance)
- **THEN** the claim regex claims the Spotify skill on the `podcast` keyword
- **AND** the scoped LLM emits `play_spotify(show = "Hard Fork")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Hard%20Fork` and picks the top show
- **AND** fetches the most-recent episode via `GET /v1/shows/<id>/episodes?limit=1`
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:<id>"]}` and the librespot device's id

#### Scenario: Explicit podcast marker — "play the X podcast" plays the latest episode

- **WHEN** the user utters "play the Hard Fork podcast"
- **THEN** the scoped LLM emits `play_spotify(show = "Hard Fork")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Hard%20Fork` and picks the top show
- **AND** fetches the most-recent episode via `GET /v1/shows/<id>/episodes?limit=1`
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:<id>"]}` and the librespot device's id

#### Scenario: Explicit podcast marker — "X podcast" plays the latest episode

- **WHEN** the user utters "play Pivot podcast on Spotify"
- **THEN** the scoped LLM emits `play_spotify(show = "Pivot")` with the marker noun `podcast` stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=Pivot` and picks the top show
- **AND** fetches the most-recent episode via `GET /v1/shows/<id>/episodes?limit=1`
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:<id>"]}` and the librespot device's id

#### Scenario: "latest" is stripped from the show field

- **WHEN** the user utters "play the latest hard fork podcast on spotify"
- **THEN** the scoped LLM emits `play_spotify(show = "hard fork")` with the recency filler "latest" stripped
- **AND** the orchestrator issues `GET /v1/search?type=show&q=hard%20fork`

#### Scenario: Episode lookup failure falls back to the show context

- **WHEN** a show resolves to `spotify:show:<id>`
- **AND** the `GET /v1/shows/<id>/episodes` lookup fails or returns no episodes
- **THEN** the orchestrator issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`
- **AND** the play still starts on the librespot device

#### Scenario: Latest-episode default is identical on the aggregator path

- **WHEN** the aggregator (ASR-degraded safety-net) path dispatches `play_spotify(show = "Hard Fork")`
- **THEN** the orchestrator resolves the show, fetches the most-recent episode, and plays `{"uris": ["spotify:episode:<id>"]}`
- **AND** the behaviour matches the regex-claim path (including the show-context fallback on lookup failure)

#### Scenario: Bare "play spotify" resumes a live session

- **WHEN** the user utters "play spotify" with no extractable target
- **AND** the scoped LLM emits `play_spotify` with no structured fields and an empty `query`
- **AND** the account has a resumable session (a warm `PUT /v1/me/player/play` with no body succeeds)
- **THEN** the orchestrator does NOT search or treat this as a validation error
- **AND** playback resumes without any device lookup or transfer call
- **AND** the orchestrator speaks a short confirmation ("Resuming Spotify.")
- **AND** `current_provider` flips to Spotify

#### Scenario: Bare "play spotify" cold-replays this session's last content

- **WHEN** the user utters "play spotify" with no extractable target
- **AND** the warm resume (`PUT /v1/me/player/play` with no body) returns 404 (no active device/session)
- **AND** the orchestrator has a per-provider memory of Spotify content it played earlier this session
- **THEN** the orchestrator looks up the kitchen (`Radiobox`) device by name, transfers to it, and plays the remembered context
- **AND** speaks the "Resuming Spotify." confirmation
- **AND** `current_provider` flips to Spotify

#### Scenario: Bare "play spotify" cold-replay recovers a hijacked/drifted kitchen device exactly like an entity-ful play

- **WHEN** the user utters "play spotify" with no extractable target
- **AND** the warm resume returns 404
- **AND** the orchestrator has a per-provider memory of Spotify content it played earlier this session
- **AND** the kitchen (`Radiobox`) device is absent from `GET /v1/me/player/devices` (hijacked) OR is listed but its transfer 5xxs (drifted)
- **THEN** the orchestrator triggers reclaim (device-absent case) or the restart-only force-stop trigger (listed-but-drifted case), waits for the device to become usable within the bounded timeout, and retries the cold-replay play exactly once — the SAME recovery the entity-ful play path performs per `spotify-speaker-reclaim`
- **AND** on recovery, playback resumes, the "Resuming Spotify." confirmation is spoken, and `current_provider` flips to Spotify
- **AND** if recovery does not complete within the timeout, the orchestrator speaks the same terminal offline/unreachable error the entity-ful path would speak — NOT a clarification

#### Scenario: Bare "play spotify" with nothing to resume opens a clarification, not a validation error

- **WHEN** the user utters "play spotify" with no extractable target
- **AND** the warm resume returns 404
- **AND** the orchestrator has no per-provider memory of Spotify content played this session
- **THEN** the orchestrator speaks "What would you like to play on Spotify?" as a spoken clarification follow-up
- **AND** the turn is recorded as a successful dispatch, NOT a `Validation`-kind skill failure
- **AND** no error TTS span fires for this turn

#### Scenario: A Spotify API error while checking a bare play's resumability is mapped like any other Spotify error

- **WHEN** the user utters "play spotify" with no extractable target
- **AND** the warm resume call fails with a 5xx (not a 404)
- **THEN** the orchestrator does NOT open a clarification and does NOT attempt a cold replay
- **AND** the failure is mapped through the same error-to-spoken-text mapping used for the entity-ful play path (e.g. "Sorry, Spotify isn't reachable right now.")

#### Scenario: Structured search miss falls back to a free-text retry (F6 replay)

- **WHEN** the user utters "play music fashion film on spotify" with no artist mentioned
- **AND** the scoped LLM emits `play_spotify(track = "music fashion film")` with no `artist`
- **AND** the orchestrator issues `GET /v1/search?type=track&q=track:%22music%20fashion%20film%22` and it returns zero tracks
- **THEN** the orchestrator retries once with `GET /v1/search?type=track&q=music%20fashion%20film` (the same field's value as plain words, no `track:` qualifier, no quotes)
- **AND** the free-text retry returns the matching track
- **AND** the orchestrator plays that track — the turn does NOT end in "I couldn't find anything for music fashion film on Spotify."

#### Scenario: Both the structured and free-text searches miss

- **WHEN** a structured search (e.g. `track:"nonexistent xyzzy"`) returns zero results
- **AND** the free-text retry (`nonexistent xyzzy`) also returns zero results
- **THEN** the orchestrator does NOT start playback
- **AND** the orchestrator returns the existing spoken response: "I couldn't find anything for nonexistent xyzzy on Spotify."
- **AND** no third search attempt is made

#### Scenario: A structured search hit does not trigger the free-text retry

- **WHEN** the user utters "play running up that hill by placebo on Spotify"
- **AND** the structured search (`track:"running up that hill" artist:placebo`) returns a matching track on the first attempt
- **THEN** the orchestrator issues exactly one `GET /v1/search` request
- **AND** plays the picked track without any second search call

#### Scenario: A structured album search misses and the free-text retry finds it

- **WHEN** the user utters "play the Sam's Town album on Spotify"
- **AND** the scoped LLM emits `play_spotify(album = "Sam's Town")`
- **AND** the structured search `GET /v1/search?type=album&q=album:%22Sam%27s%20Town%22` returns zero albums
- **THEN** the orchestrator retries once with `GET /v1/search?type=album&q=Sam%27s%20Town` (the album name as plain words, no `album:` qualifier, no quotes)
- **AND** the free-text retry returns the matching album
- **AND** the orchestrator plays that album

#### Scenario: A show-dominant search with a stray secondary field never issues a garbled free-text retry

- **WHEN** the scoped LLM emits `play_spotify(show = "Hard Fork", artist = <a stray or hallucinated value>)` (a `show`-dominant query with an unexpected secondary field also set)
- **AND** the structured search `GET /v1/search?type=show&q=Hard%20Fork` (the structured builder's show short-circuit already discards the stray field) returns zero shows
- **THEN** the orchestrator SHALL NOT issue a second search — the free-text rendering also short-circuits to the show name alone, is identical to the structured query, and the retry is skipped
- **AND** the orchestrator does NOT start playback of a different show
- **AND** the orchestrator returns the existing spoken response: "I couldn't find anything for Hard Fork on Spotify."

### Requirement: Spotify Connect device is addressed by name on every play

The Spotify client SHALL look up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices` immediately before each `play_spotify` invocation. It SHALL NOT cache a `device_id` between invocations. The client SHALL always issue `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id before `PUT /v1/me/player/play`, regardless of the device list's reported `is_active`. The `is_active`-skips-transfer optimisation is removed because Spotify's `is_active` flag can drift from reality in multi-device households (a recently-paused phone can leave the Radiobox device reported as active while playback would route elsewhere).

When a **user-initiated** `play_spotify` finds no device named `Radiobox` in `GET /v1/me/player/devices`, the orchestrator SHALL attempt a reclaim of the kitchen Connect device (per the `spotify-speaker-reclaim` capability) and, if `Radiobox` re-registers within the reclaim timeout, retry the play exactly once. The spoken error "The kitchen speaker isn't online for Spotify." SHALL be the terminal fallback, emitted only when the device is still absent after the reclaim attempt. Background audio-ducking `pause`/`unpause` calls SHALL NOT trigger reclaim and SHALL remain best-effort.

A `403` "Restriction violated" answer to `PUT /v1/me/player/play` SHALL NOT by itself decide the outcome of a play: Spotify gives it both when playback starts anyway (a play issued just after librespot restarted) and when librespot could not load the item. The play SHALL count as started only once librespot reports `playing` at or after the start of that play, within a bounded confirmation window (default 5 s, the auto-resume confirmation window). Without that report the play SHALL be treated as a rejected play: no success is reported, the device is not remembered as the playing device, and the user hears the same spoken error as for any other rejected play: "Sorry, Spotify wouldn't play that." The Spotify-unreachable wording is reserved for requests Spotify did not answer, or answered with a `5xx`.

A single track or a single episode is played as `uris: [<item>]`. When that play is answered `403` "Restriction violated" and the item's context is known — a track's album from the search result, or an episode's show from the show it was resolved from (the latest episode, or one picked by an episode selector, on both the regex-claim and aggregator paths) — the orchestrator SHALL retry the play once, at once (without waiting the confirmation window first), on the same device: a track as `{ "context_uri": "<album>", "offset": { "uri": "<track>" } }`, an episode as `{ "context_uri": "<show>", "offset": { "uri": "<episode>" } }`. This retry is the one exception to an episode being dispatched with the `uris` body. The retry's answer SHALL be judged by the same rules as any play, including the confirmation rule for a `403` "Restriction violated". No other kind of play, no other failure (including a `403` that is not "Restriction violated"), no track whose album is not known and no episode whose show is not known (a remembered item replayed by URI) is retried this way. After the track the album carries on; after the episode the show carries on.

#### Scenario: Device lookup precedes every play

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **THEN** the Spotify client calls `GET /v1/me/player/devices` first
- **AND** picks the device whose `name == "Radiobox"`
- **AND** uses the returned `device_id` only for the play call about to follow
- **AND** discards the `device_id` after the play call completes

#### Scenario: Transfer always precedes play, regardless of reported is_active

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **THEN** the client issues `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id
- **AND** then issues `PUT /v1/me/player/play` with the chosen `context_uri` (or `uris`) and the same `device_id`
- **AND** the transfer call is issued whether the device reports `is_active = true` or `is_active = false`

#### Scenario: Forced-focus on another device still routes playback to Radiobox

- **GIVEN** the user's phone has Spotify open and is the most recently focused Connect device
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **WHEN** the orchestrator dispatches `play_spotify("the killers")`
- **THEN** the transfer call lands focus on the Radiobox device before the play call
- **AND** playback routes through the kitchen librespot container, not the phone

#### Scenario: Device hijacked — reclaim restores it and the play retries

- **WHEN** the orchestrator dispatches a user-initiated `play_spotify(query)`
- **AND** `GET /v1/me/player/devices` does not include a device named "Radiobox" (taken over by another account)
- **THEN** the orchestrator triggers a reclaim and waits for `Radiobox` to re-register within the reclaim timeout
- **AND** on reappearance, retries the play once, transferring to and starting playback on `Radiobox`
- **AND** no spoken error is produced

#### Scenario: Device not found and reclaim fails returns a spoken error

- **WHEN** a user-initiated `play_spotify` finds no device named "Radiobox" in `GET /v1/me/player/devices`
- **AND** a reclaim attempt does not restore `Radiobox` within the timeout
- **THEN** the orchestrator returns a spoken response: "The kitchen speaker isn't online for Spotify."
- **AND** no `PUT /v1/me/player/play` request is issued
- **AND** no `PUT /v1/me/player` transfer request is issued

#### Scenario: A refused play that starts anyway is a success

- **GIVEN** the transfer to `Radiobox` is accepted
- **WHEN** `PUT /v1/me/player/play` answers `403` "Restriction violated"
- **AND** librespot reports `playing` within the confirmation window
- **THEN** the play succeeds and no spoken error is produced
- **AND** `Radiobox` is remembered as the device the play started on

#### Scenario: A refused play that never starts is a failure

- **GIVEN** the transfer to `Radiobox` is accepted
- **WHEN** `PUT /v1/me/player/play` answers `403` "Restriction violated"
- **AND** librespot does not report `playing` within the confirmation window (a `playing` from before this play does not count)
- **THEN** the play fails as a rejected play (`spotify_play_failed` on the MCP surface; on the voice path the user hears "Sorry, Spotify wouldn't play that.", not the Spotify-unreachable error, because Spotify answered)
- **AND** no success is reported for the turn
- **AND** `Radiobox` is not remembered as the device the play started on

#### Scenario: A refused track play is retried as its album and plays

- **GIVEN** the search picked a track whose album is known, and the transfer to `Radiobox` is accepted
- **WHEN** `PUT /v1/me/player/play` with `uris: [<track>]` answers `403` "Restriction violated"
- **THEN** the orchestrator at once sends one more `PUT /v1/me/player/play` on the same device with `{ "context_uri": "<album>", "offset": { "uri": "<track>" } }`
- **AND** when that is accepted the play succeeds, `Radiobox` is remembered as the device the play started on, and the result names the track that was asked for

#### Scenario: A refused track play whose retry is also refused is a failure

- **GIVEN** the search picked a track whose album is known, and the transfer to `Radiobox` is accepted
- **WHEN** the `uris` play and its album retry both answer `403` "Restriction violated"
- **AND** librespot does not report `playing` within the confirmation window
- **THEN** exactly two play requests were sent and the play fails as a rejected play, as in "A refused play that never starts is a failure"

#### Scenario: A refused episode play is retried as its show and plays

- **GIVEN** a show resolved to one of its episodes, so the episode's show is known, and the transfer to `Radiobox` is accepted
- **WHEN** `PUT /v1/me/player/play` with `uris: [<episode>]` answers `403` "Restriction violated"
- **THEN** the orchestrator at once sends one more `PUT /v1/me/player/play` on the same device with `{ "context_uri": "<show>", "offset": { "uri": "<episode>" } }`
- **AND** when that is accepted the play succeeds and `Radiobox` is remembered as the device the play started on

#### Scenario: A refused episode play whose retry is also refused is a failure

- **GIVEN** a show resolved to one of its episodes, and the transfer to `Radiobox` is accepted
- **WHEN** the `uris` play and its show retry both answer `403` "Restriction violated"
- **AND** librespot does not report `playing` within the confirmation window
- **THEN** exactly two play requests were sent and the play fails once as a rejected play, as in "A refused play that never starts is a failure", so the user hears one spoken error

#### Scenario: A refused episode play with no known show is not retried

- **GIVEN** an episode is played whose show is not known, and the transfer to `Radiobox` is accepted
- **WHEN** `PUT /v1/me/player/play` with `uris: [<episode>]` answers `403` "Restriction violated"
- **THEN** no second play request is sent and the play is judged as in "A refused play that never starts is a failure"
