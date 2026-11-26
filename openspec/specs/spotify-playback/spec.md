## Purpose

Voice-driven Spotify playback control enables discovery and playback management through the Spotify Web API, with track skip, restart, and volume control across the family's kitchen device.

## Requirements

### Requirement: Voice-initiated Spotify track, album, artist, and playlist playback

The orchestrator SHALL accept voice utterances of the form "play \<query\> on Spotify" (and natural variants) and respond by playing a Spotify track, album, artist, playlist, or show (podcast) whose metadata best matches the user's intent, on the household's kitchen-paired Spotify Connect receiver. The scoped LLM call SHALL extract structured fields (`track`, `album`, `artist`, `playlist`, `show`, `genre`, `year`) from the utterance and pass them to the search builder. The search builder SHALL construct a Spotify Web API query using the field-filter syntax (`track:`, `album:`, `artist:`, `genre:`, `year:` — and a freeform `q=<X>` for `playlist` and `show`) and SHALL select `type=` to match the dominant field. When a structured search (one or more of `track`/`album`/`artist`/`playlist`/`show`/`genre`/`year` set) returns zero results, the orchestrator SHALL retry the search exactly once as a free-text query — the same populated fields joined as plain words with no `field:` qualifiers and no quoting — against the SAME `type=` selection, before falling through to the zero-result response; when the free-text rendering would be identical to the structured query already sent (e.g. an artist-only, playlist-only, or freeform-`query` search, which are already bare), the retry SHALL be skipped. The free-text rendering SHALL mirror the structured builder's `show`-dominance short-circuit: when `show` is set and neither `track` nor `album` is set, the free-text query SHALL be the show name alone, with any other populated field (e.g. a stray or hallucinated `artist`) ignored — this keeps the free-text rendering identical to the structured one for every show-dominant query, so the retry is always skipped rather than ever sending a broadened `type=show` relevance search built from a garbled query that could match a different show. When the LLM emits no structured fields, the search SHALL fall back to a freeform query against `type=artist,album,playlist` using the previous heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist). The artist exact-match step SHALL consider every returned artist, not only the first: an artist whose name matches the query exactly after normalisation (lowercase, non-alphanumerics dropped) SHALL win. For an artist-only request (the `artist` field set; not a freeform `query`), when no returned artist matches exactly the orchestrator SHALL compare Double Metaphone codes (ignoring codes shorter than 2 characters) of the normalised artist field and each artist name, and pick the most popular artist whose code matches (a sound-alike), preferring the earlier Spotify rank on equal or absent popularity, before the Spotify-owned playlist step. An exact match SHALL always win over a sound-alike, however popular. A sound-alike pick SHALL play immediately, without confirmation, and the orchestrator SHALL speak "Playing \<artist name\>" using the artist's Spotify name so a wrong guess costs one "stop"; every other pick stays silent (the music itself is the ack). The `spotify search attempt` log line SHALL carry the picked name, kind and URI, whether the pick was a sound-alike, and the top returned artist's name when the artist steps did not take the pick. The `show` field SHALL NOT participate in the no-fields fallback; show resolution requires an explicit marker.

When the utterance contains an explicit type-marker noun adjacent to the target name — i.e. `the track <X>` / `<X> track`, `the album <X>` / `<X> album`, `the playlist <X>` / `<X> playlist`, or `the podcast <X>` / `<X> podcast` (and the `the <X> <marker>` variant of any of these) — the scoped LLM SHALL set the matching structured field deterministically (`track`, `album`, `playlist`, or `show` respectively) regardless of lexical-cue guessing. The marker noun itself SHALL be stripped from the field value. When a `by <Y>` clause is also present and the marker is `track` or `album`, `artist` SHALL be set from `Y`. The `by <Y>` clause SHALL NOT apply when the marker is `podcast` — podcast names are passed through to Spotify's search verbatim, including any trailing host or descriptor clause.

For show (podcast) plays, after a show resolves to `spotify:show:<id>` the orchestrator SHALL fetch the most-recent episode (`GET /v1/shows/{id}/episodes?limit=1`, position 0) and play that single episode via `{"uris": ["spotify:episode:<id>"]}` by default, rather than the show context. When the episode lookup fails or returns no episodes, the orchestrator SHALL fall back to playing the show context (`{"context_uri": "spotify:show:<id>"}`) so the play still starts. The scoped LLM SHALL strip recency filler ("latest", "newest", "the") from the `show` field, the same way it strips filler from `track` / `album` / `playlist`. A `spotify:episode:<id>` URI SHALL be dispatched with the `{"uris": [...]}` body (not `context_uri`), the same body shape used for a single track.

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

### Requirement: Spotify Connect receiver runs as a pinned-version librespot container outside the gluetun netns

The deployment SHALL run a librespot Quadlet container on the kitchen Pi (and on the UTM dev mirror) that advertises a Spotify Connect device named `Radiobox` on the LAN. The container SHALL:

- pin to a specific librespot image version (NOT track `latest`), so Spotify Connect protocol changes do not arrive uncoordinated;
- on the Pi (`pipewire_enabled`), use `--backend pulseaudio` over the shared PipeWire socket volume, with no `--ipc=host` and no `/dev/snd`; only on the `pipewire_enabled: false` rollback path run with `--ipc=host` so its ALSA dmix shares the host's SysV SHM with the other audio sinks (mpv, piper, canned-confirm);
- use `--network host` so its zeroconf advertisement is visible to phones on the LAN;
- live outside the gluetun netns (Spotify is not geo-gated; UK egress would be wasteful and would couple Spotify reliability to gluetun's);
- on the rollback path, emit audio to the same baked ALSA alias as the other Pi sinks, configured per host.

#### Scenario: librespot Quadlet ships pinned, with the required Podman flags

- **WHEN** the librespot container starts on the Pi via Quadlet
- **THEN** the `Image=` field references a specific version tag (e.g. `giof71/librespot:bookworm-2026-03-14`), not `latest`
- **AND** the container is launched with `--network host`
- **AND** the container is NOT joined to the gluetun netns
- **AND** with `pipewire_enabled` (the Pi), librespot uses `--backend pulseaudio` over the shared PipeWire socket volume (`PULSE_SERVER` set), with no `--ipc=host` and no `/dev/snd` device
- **AND** only on the `pipewire_enabled: false` rollback path does it run with `--ipc=host` and `--backend alsa --device` pointing at the baked ALSA alias used by the other sinks on that host

#### Scenario: librespot advertises a discoverable Connect device on the LAN

- **WHEN** the librespot container is healthy
- **AND** a phone signed into the kitchen Spotify account opens the Spotify app on the same LAN
- **THEN** "Radiobox" appears in the Spotify Connect device picker on the phone
- **AND** tapping "Radiobox" pairs the device to the kitchen account
- **AND** audio routes to the Pi's speaker

#### Scenario: First-boot pairing is documented as a deploy-side step, not code

- **WHEN** the operator deploys the librespot container for the first time on a fresh Pi
- **THEN** the documentation (design/DESIGN.md packaging section and the librespot Quadlet header) directs the operator to complete librespot's one-time OAuth login once: open the URL librespot prints in its journal (via an SSH port-forward to the `--oauth-port`, 8898) in a browser signed into the kitchen Spotify account
- **AND** subsequent boots of the librespot container do NOT require re-pairing, because the credentials persist in the `radiobox-librespot-cache` volume
- **AND** there is no automated pairing handshake in the orchestrator or deploy code

### Requirement: Spotify Web API client is owned by the orchestrator, with PKCE-issued refresh token

The orchestrator SHALL host a Spotify Web API client in-process (Rust, reqwest-based). The client SHALL:

- load a refresh token from `/var/lib/radiobox/spotify-token.json` (file mode `0600`, orchestrator-UID-owned) at boot;
- perform an access-token refresh at boot to confirm credentials; enter a degraded state if the refresh fails;
- refresh on `401` responses and proactively when the access token has ≤5 minutes remaining;
- persist a new refresh token back to the same file if Spotify rotates it during refresh;
- gate concurrent refresh attempts with an internal `tokio::sync::Mutex`.

The refresh token SHALL be issued by a one-time bootstrap binary (`spotify-auth`, invoked via `make spotify-auth`) that drives the Authorization Code + PKCE flow with a `http://127.0.0.1:8888/callback` loopback redirect. No Spotify client secret SHALL be required, embedded, or stored.

When the bootstrap is invoked with a Pi target (`--pi-host <user@host>`, or via `make spotify-auth PI_HOST=<user@host>`), the bootstrap SHALL deliver the token file to the production location on the Pi (`/var/lib/radiobox/spotify/spotify-token.json`, root-owned, mode `0600`) in a single command, without the operator needing to manually escalate privileges. The delivery SHALL stage the token to a user-writable path on the Pi (e.g. `/tmp/`), then `sudo install` it into place with the correct owner and mode, then remove the staging file. If the Pi-side `sudo install` step fails (e.g. no passwordless sudo for the operator), the bootstrap SHALL exit non-zero with a clear diagnostic.

The orchestrator's aggregator-init prompt-assembly path SHALL NOT construct a stub `SpotifyClient`. `LlmAggregate::from_registry` reads `system_prompt_fragment()` and `tool_subset()` from the real registered `SpotifySkill`, and real dispatch goes through the orchestrator's real Spotify client loaded from `/var/lib/radiobox/spotify-token.json`. Prompt assembly SHALL NOT emit `WARN SpotifyClient degraded` (or equivalent boot-refresh-failure log lines). The real client's boot-refresh failure WARN remains in place so genuinely revoked tokens are still loud.

#### Scenario: Bootstrap issues a refresh token via PKCE on the laptop

- **WHEN** an operator runs `make spotify-auth` on the laptop, signed into the kitchen Spotify account in the laptop browser
- **THEN** the bootstrap binary opens `https://accounts.spotify.com/authorize` with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing` and a PKCE code challenge
- **AND** captures the authorization code on the `http://127.0.0.1:8888/callback` loopback redirect
- **AND** exchanges the code for an access token and refresh token (no client secret involved)
- **AND** produces `{ refresh_token, client_id, obtained_at, scopes }` JSON
- **AND** by default delivers it to the Pi (see the PI_HOST scenario), leaving no token file on the laptop
- **AND** only with `LOCAL=1` (the binary run without `--pi-host`) writes it to a local target path (default `./spotify-token.json`)

#### Scenario: Bootstrap with PI_HOST delivers the token into place in a single command

- **GIVEN** the operator's SSH user on the Pi has passwordless sudo for `install`
- **WHEN** the operator runs `make spotify-auth CLIENT_ID=<id> PI_HOST=<user@host>`
- **AND** the PKCE flow completes
- **THEN** the bootstrap stages the token to a user-writable path on the Pi (e.g. under `/tmp/`)
- **AND** runs `ssh <user@host> sudo install -o root -g root -m 600 <staged-path> /var/lib/radiobox/spotify/spotify-token.json`
- **AND** removes the staged file from the Pi after the install succeeds
- **AND** the operator does NOT need to run any additional `scp` or `ssh sudo` command manually

#### Scenario: Bootstrap with PI_HOST surfaces a clear error when sudo install fails

- **GIVEN** the operator's SSH user on the Pi does NOT have passwordless sudo for `install`
- **WHEN** the operator runs `make spotify-auth CLIENT_ID=<id> PI_HOST=<user@host>`
- **THEN** the `sudo install` step prompts for the sudo password (acceptable interactive behaviour) OR exits non-zero
- **AND** the bootstrap exits non-zero with a clear diagnostic identifying which step failed (`sudo install` vs `scp`)
- **AND** the staged file on the Pi (if present) is left in place for the operator to inspect

#### Scenario: Orchestrator boot validates the refresh token

- **WHEN** the orchestrator starts with `/var/lib/radiobox/spotify-token.json` present
- **THEN** the Spotify client performs an immediate refresh to obtain an access token
- **AND** logs success at INFO if the refresh returns 200
- **AND** enters a degraded state and logs WARN if the refresh returns a 4xx
- **AND** orchestrator boot does NOT abort on Spotify refresh failure (other skills remain available)

#### Scenario: Aggregator prompt assembly does not emit degraded warnings

- **WHEN** the orchestrator boots and builds the LLM aggregate from the skill registry (`LlmAggregate::from_registry`)
- **THEN** no extra `SpotifyClient` is constructed for prompt assembly; the aggregator reads `system_prompt_fragment` and `tool_subset` from the real registered `SpotifySkill`
- **AND** the boot log shows at most one `SpotifyClient degraded` WARN per orchestrator boot, emitted only by the real client when `/var/lib/radiobox/spotify-token.json` is missing or malformed
- **AND** the aggregator still receives the Spotify `system_prompt_fragment` and `tool_subset`

#### Scenario: Refresh token rotation is persisted

- **WHEN** a refresh response includes a new `refresh_token` field
- **THEN** the orchestrator writes the new token to `/var/lib/radiobox/spotify-token.json` (atomic rename) with mode `0600`
- **AND** subsequent refreshes use the rotated token

#### Scenario: Degraded state produces a spoken error on Spotify utterance

- **WHEN** the orchestrator is in the Spotify-unauthorised degraded state
- **AND** the user utters "play the Beatles on Spotify"
- **THEN** the orchestrator returns a spoken response: "Sorry, Spotify isn't authorised right now."
- **AND** no Spotify Web API call is attempted
- **AND** the activations record marks `route_path = claimed`, `skill = spotify`, `outcome = error` (the activations-buffer outcome set has no degraded value)

### Requirement: Spotify Connect device is addressed by name on every play

The Spotify client SHALL look up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices` immediately before each `play_spotify` invocation. It SHALL NOT cache a `device_id` between invocations. The client SHALL always issue `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id before `PUT /v1/me/player/play`, regardless of the device list's reported `is_active`. The `is_active`-skips-transfer optimisation is removed because Spotify's `is_active` flag can drift from reality in multi-device households (a recently-paused phone can leave the Radiobox device reported as active while playback would route elsewhere).

When a **user-initiated** `play_spotify` finds no device named `Radiobox` in `GET /v1/me/player/devices`, the orchestrator SHALL attempt a reclaim of the kitchen Connect device (per the `spotify-speaker-reclaim` capability) and, if `Radiobox` re-registers within the reclaim timeout, retry the play exactly once. The spoken error "The kitchen speaker isn't online for Spotify." SHALL be the terminal fallback, emitted only when the device is still absent after the reclaim attempt. Background audio-ducking `pause`/`unpause` calls SHALL NOT trigger reclaim and SHALL remain best-effort.

A `403` "Restriction violated" answer to `PUT /v1/me/player/play` SHALL NOT by itself decide the outcome of a play: Spotify gives it both when playback starts anyway (a play issued just after librespot restarted) and when librespot could not load the item. The play SHALL count as started only once librespot reports `playing` at or after the start of that play, within a bounded confirmation window (default 5 s, the auto-resume confirmation window). Without that report the play SHALL be treated as a rejected play: no success is reported, the device is not remembered as the playing device, and the user hears the same spoken error as for any other rejected play: "Sorry, Spotify wouldn't play that." The Spotify-unreachable wording is reserved for requests Spotify did not answer, or answered with a `5xx`.

A single track is played as `uris: [<track>]`. When that play is answered `403` "Restriction violated" and the track's album is known from the search result, the orchestrator SHALL retry the play once, at once (without waiting the confirmation window first), on the same device as `{ "context_uri": "<album>", "offset": { "uri": "<track>" } }`. The retry's answer SHALL be judged by the same rules as any play, including the confirmation rule for a `403` "Restriction violated". No other kind of play, no other failure, and no track whose album is not known (a remembered item replayed by URI) is retried this way. After the track the album carries on.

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

### Requirement: Spotify next and previous on the named Connect device

The orchestrator's Spotify Web API client SHALL expose `next()` and `previous()` methods that POST to `/v1/me/player/next` and `/v1/me/player/previous` respectively, targeting the resolved `device_id` of the named librespot device (`"Radiobox"` by default). Both methods SHALL look up the device by name immediately before the call, mirroring the pattern used by `play()` and `pause()`.

When the Spotify Web API returns success (HTTP 2xx with empty body), the orchestrator SHALL return `{ ok: true, result: { action: "next"|"previous", provider: "spotify" } }`. When the API returns 404 (no active device or no session), the orchestrator SHALL return `{ ok: false, error: { kind: "spotify_no_active_session", message: "nothing's playing on Spotify" } }`.

#### Scenario: Skip succeeds against a live Spotify session

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device "Radiobox" is the active Spotify device with a track playing
- **AND** the orchestrator calls `SpotifyClient::next()`
- **THEN** the client POSTs `/v1/me/player/next?device_id=<resolved_id>` with no body
- **AND** the response is HTTP 204
- **AND** `next()` returns `Ok(())`

#### Scenario: Previous succeeds against a live Spotify session

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device is the active Spotify device
- **AND** the orchestrator calls `SpotifyClient::previous()`
- **THEN** the client POSTs `/v1/me/player/previous?device_id=<resolved_id>`
- **AND** `previous()` returns `Ok(())`

#### Scenario: Skip with no active session surfaces a typed error

- **WHEN** the Spotify Web API client is authorised
- **AND** no Spotify session is active (idle device or device not found)
- **AND** the orchestrator calls `SpotifyClient::next()`
- **THEN** the Web API returns HTTP 404
- **AND** `next()` returns `Err(SpotifyError::NoActiveSession)`
- **AND** the orchestrator returns a failure envelope (`ok: false`, error naming `spotify_no_active_session`) and speaks "nothing's playing on Spotify" as its spoken error, not via the `confirmation` field

### Requirement: Spotify restart-track via seek to position 0

The orchestrator's Spotify Web API client SHALL expose a `restart_track()` (or `seek_to_zero()`) method that PUTs to `/v1/me/player/seek?position_ms=0&device_id=<resolved_id>`. This is the only Spotify seek surface for this slice; arbitrary seeks are out of scope.

When the Spotify Web API returns success (HTTP 2xx), `restart_track()` SHALL return `Ok(())`. When the API returns 404 (no active session), it SHALL return `Err(SpotifyError::NoActiveSession)`. The orchestrator SHALL surface a spoken "nothing's playing on Spotify" as the spoken error of a `spotify_no_active_session` failure envelope on `NoActiveSession`, not via the envelope's `confirmation` field.

#### Scenario: Restart succeeds against an active Spotify track

- **WHEN** the Spotify Web API client is authorised
- **AND** the named device is the active Spotify device with a track playing at any position > 0
- **AND** the orchestrator calls `SpotifyClient::restart_track()`
- **THEN** the client PUTs `/v1/me/player/seek?position_ms=0&device_id=<resolved_id>` with no body
- **AND** the response is HTTP 204
- **AND** `restart_track()` returns `Ok(())`

#### Scenario: Restart with no active session surfaces a typed error

- **WHEN** no Spotify session is active
- **AND** the orchestrator calls `SpotifyClient::restart_track()`
- **THEN** the Web API returns HTTP 404
- **AND** `restart_track()` returns `Err(SpotifyError::NoActiveSession)`
- **AND** the orchestrator surfaces a spoken "nothing's playing on Spotify"

### Requirement: librespot initial volume is pinned at 100 on the kitchen Pi

The kitchen Pi deployment SHALL pin `librespot_initial_volume: "100"` in [deploy/ansible/inventory/host_vars/radiobox-pi.yml](../../../deploy/ansible/inventory/host_vars/radiobox-pi.yml). The group_vars/all.yml default of `"75"` remains in place for UTM/dev hosts where SPL calibration has not been performed.

This pins librespot's Connect-protocol internal volume at 100% on container startup. Spotify's `--enable-volume-normalisation` (already on, basic method, -14 LUFS target) limits PCM peaks to ≤ -1 dBFS, so librespot at 100 is pass-through (not amplification) and the DAC sees a sub-clip signal — no clipping risk.

The orchestrator SHALL NOT call any Spotify Web API volume endpoint from the voice path. Voice "louder" / "quieter" routes to host ALSA via the resolver `/volume/host` endpoint for both providers (see the playback spec's "playback_control routes by current_provider" requirement).

Drift from the pinned value is accepted: if a family member nudges the Spotify mobile app's volume slider during a session, the Connect protocol pushes the new value to librespot and the orchestrator does not write it back. Recovery is via voice "louder" through host ALSA, which raises the perceived loudness without arguing with the Connect protocol.

#### Scenario: librespot starts at volume 100 on the Pi

- **WHEN** the radiobox-librespot Quadlet container is started on the kitchen Pi
- **THEN** the librespot process is invoked with `--initial-volume 100`
- **AND** the value of `librespot_initial_volume` rendered into the container template comes from `deploy/ansible/inventory/host_vars/radiobox-pi.yml`

#### Scenario: Spotify mobile-app slider drift is accepted

- **WHEN** librespot is at internal volume 100
- **AND** a family member drags the Spotify mobile app volume slider down to 70 during playback
- **AND** an MCP client POSTs `{ "action": "volume_up" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call any Spotify Web API volume endpoint
- **AND** the orchestrator does NOT reset librespot's internal volume to 100
- **AND** the orchestrator POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host`
- **AND** the host ALSA Master is raised by 10%, making everything in the room louder

### Requirement: Podcast marker forces Spotify routing without BBC cross-check

When the user utterance includes the `podcast` marker noun adjacent to the target name (or any of the marker patterns listed in the modified "Voice-initiated Spotify track, album, artist, playlist, and show playback" requirement), the orchestrator SHALL route to `play_spotify` and SHALL NOT consult the BBC resolver's `podcasts.yaml` tier1 catalog as a routing fallback. The marker noun `podcast` is treated as a behavioural signal (the user wants Spotify's resume semantics) rather than a provider tag. If Spotify's `type=show` search returns zero results, the orchestrator SHALL surface the existing zero-result spoken response ("I couldn't find anything for \<query\> on Spotify") and SHALL NOT silently reroute the request to the BBC `play_audio` path.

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
- **THEN** the orchestrator SHALL surface the spoken response: "I couldn't find anything for \<query\> on Spotify."
- **AND** SHALL NOT route the request to `play_audio`
- **AND** SHALL NOT consult `resolver/podcasts.yaml`

#### Scenario: Unmarkered show name continues to route to BBC

- **WHEN** the user utters "play in our time" (no `podcast` marker, no "on spotify")
- **THEN** the orchestrator SHALL route via the existing aggregator path
- **AND** the LLM SHALL select `play_audio` for the BBC tier1 catalog hit
- **AND** the Spotify skill SHALL NOT claim or dispatch this utterance

### Requirement: Spotify episode selector by position and relative date

The orchestrator SHALL accept an `episode` structured field on `play_spotify` that selects a specific episode of a resolved show by position/ordinal or by relative date. When an `episode` selector is present, the orchestrator SHALL resolve the selected episode from the fetched episode page (a single page, newest-first, via `GET /v1/shows/{id}/episodes`) instead of the default position-0 latest episode. When no `episode` selector is present, the orchestrator SHALL keep the latest-episode default (position 0) defined by the show-playback behaviour of the "Voice-initiated Spotify track, album, artist, and playlist playback" requirement.

The scoped LLM SHALL extract the selector token into `episode` verbatim, stripped of the filler nouns "the" / "episode" / "one" (e.g. "play the previous Hard Fork episode" → `show = "Hard Fork", episode = "previous"`). The same extraction rule SHALL apply on the aggregator (ASR-degraded) path. The orchestrator SHALL classify the token deterministically (no LLM in the selection path) as one of: relative ordinal, absolute ordinal, or relative date; an unclassifiable token SHALL be treated as "no selector" (default latest).

When an `episode` selector is present but resolves no episode (out-of-range ordinal, nothing playing for a relative ordinal, no episode on/before the target date), the orchestrator SHALL speak a specific "I couldn't find that episode." response and SHALL NOT play — it SHALL NOT silently fall back to the latest episode. When the episode-list lookup itself fails (transport error, 5xx) or returns no episodes, the orchestrator SHALL instead fall back to playing the show context (`PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`) so the play still starts; this lookup-failure fallback is distinct from a selector that resolves nothing.

Position/ordinal selection operates over the newest-first episode page:

- **Relative ordinals** ("previous" / "before" / "next" / "after") SHALL resolve against the currently-playing episode: the orchestrator reads `GET /v1/me/player/currently-playing` (with `additional_types=episode` so podcast episodes are returned), locates that episode's index in the page, and steps to the older neighbour for "previous"/"before" (index **+1**, since the page is newest-first) or the newer neighbour for "next"/"after" (index **-1**). When nothing is playing, or the playing item is not in the page, the orchestrator SHALL speak "I couldn't find that episode." and SHALL NOT play.
- **Absolute ordinals** ("first" / "second" / "third" / "latest" / a bare number N) SHALL index the page directly, 1-based, newest-first ("first"/"latest" = position 0, "second" = position 1, "N" = position N-1). An out-of-range index SHALL speak "I couldn't find that episode." and SHALL NOT play.

Relative-date selection SHALL parse the token via a deterministic `parse_relative_date(token, today)` supporting "yesterday", weekday names (most recent past occurrence), "last \<weekday\>", and "last week" (7 days back). The orchestrator SHALL select the episode whose `release_date` is nearest on-or-before the target date. When the resolved show's `release_date_precision` is coarser than `day` (month/year only), date selection SHALL speak a specific "I can't pick an episode by day for that show." and SHALL NOT play. When no episode falls on or before the target date, the orchestrator SHALL speak "I couldn't find that episode." and SHALL NOT play.

The selector behaviour (default-latest override, selector-miss spoken errors, and the lookup-failure show-context fallback) SHALL be identical on the regex-claim path and the aggregator (ASR-degraded safety-net) path.

#### Scenario: "previous" selects the older neighbour of the playing episode

- **GIVEN** Hard Fork's newest-first page is `[E5, E4, E3, ...]` and `E4` is currently playing
- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **THEN** the orchestrator reads `GET /v1/me/player/currently-playing`, finds `E4` at index 1
- **AND** selects `E3` (index 2, the older neighbour)
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:E3"]}`

#### Scenario: Absolute ordinal indexes the newest-first page

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "second")`
- **AND** the page is `[E5, E4, E3, ...]`
- **THEN** the orchestrator selects `E4` (position 1, 1-based newest-first)
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:E4"]}`

#### Scenario: "yesterday" selects the episode released on or before yesterday

- **GIVEN** today is 2026-05-31 and Hard Fork episodes have `release_date` `2026-05-30`, `2026-05-28`, ... at day precision
- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "yesterday")`
- **THEN** `parse_relative_date("yesterday", 2026-05-31)` yields `2026-05-30`
- **AND** the orchestrator selects the episode with `release_date = 2026-05-30`
- **AND** issues `PUT /v1/me/player/play` with that episode's `uris`

#### Scenario: "Monday" selects the most recent past Monday's episode

- **GIVEN** today is Sunday 2026-05-31
- **WHEN** the orchestrator dispatches `play_spotify(show = "Pivot", episode = "Monday")`
- **THEN** `parse_relative_date("Monday", 2026-05-31)` yields the most recent past Monday `2026-05-25`
- **AND** the orchestrator selects the episode whose `release_date` is nearest on-or-before `2026-05-25`

#### Scenario: "previous" with nothing playing speaks an error

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **AND** `GET /v1/me/player/currently-playing` reports nothing playing (or an item not in the page)
- **THEN** the orchestrator speaks "I couldn't find that episode."
- **AND** SHALL NOT issue any `PUT /v1/me/player/play`

#### Scenario: Coarse release-date precision degrades date selection to an error

- **WHEN** the orchestrator dispatches `play_spotify(show = "Some Show", episode = "yesterday")`
- **AND** the resolved show's episodes report `release_date_precision = "month"`
- **THEN** the orchestrator speaks "I can't pick an episode by day for that show."
- **AND** SHALL NOT play

#### Scenario: Selector that resolves nothing speaks, does not fall back to latest

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "5")`
- **AND** the fetched episode page has fewer than 5 episodes
- **THEN** the orchestrator speaks "I couldn't find that episode."
- **AND** SHALL NOT issue any `PUT /v1/me/player/play`
- **AND** SHALL NOT fall back to the latest episode

#### Scenario: Episode-list lookup failure falls back to the show context

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **AND** `GET /v1/shows/<id>/episodes` fails (transport error / 5xx) or returns an empty `items` list
- **THEN** the orchestrator issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`
- **AND** the play still starts on the librespot device

#### Scenario: No episode selector keeps the latest-episode default

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork")` with no `episode` field
- **THEN** the orchestrator plays the latest episode (position 0) per the show-playback behaviour
- **AND** SHALL NOT read `currently-playing` and SHALL NOT parse any date

#### Scenario: Episode selection is identical on the aggregator path

- **WHEN** the aggregator (ASR-degraded safety-net) path dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **THEN** the orchestrator resolves the selected episode and plays `{"uris": ["spotify:episode:<id>"]}`
- **AND** the behaviour (default-latest override, selector resolution, spoken misses, and the lookup-failure fallback) matches the regex-claim path
