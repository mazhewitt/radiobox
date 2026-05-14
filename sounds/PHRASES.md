# Recording script

One line = one WAV file. Each row gives the filename, the exact utterance to
speak, and the expected tool call + entity that `radiobox-voice` should emit.

Recording notes:

- Read the utterance verbatim (no added words, no repeated takes within a file).
- 16 kHz / 16-bit / mono / 1–5 s per file — see [`README.md`](README.md).
- Keep the microphone position and room tone consistent across the baseline set.
- Start and end the recording with a brief pause (~200 ms) to avoid clipping the first phoneme.

## Live radio — stations (`sounds/live-radio/`)

| File | Utterance | Expected tool | Expected entity |
|------|-----------|---------------|-----------------|
| `play-radio-1.wav` | "Play Radio 1" | `play_live_radio` | `bbc_radio_one` |
| `play-radio-2.wav` | "Play Radio 2" | `play_live_radio` | `bbc_radio_two` |
| `play-radio-3.wav` | "Play Radio 3" | `play_live_radio` | `bbc_radio_three` |
| `play-radio-4.wav` | "Play Radio 4" | `play_live_radio` | `bbc_radio_fourfm` |
| `play-radio-4-extra.wav` | "Play Radio 4 Extra" | `play_live_radio` | `bbc_radio_four_extra` |
| `play-5-live.wav` | "Play 5 Live" | `play_live_radio` | `bbc_radio_five_live` |
| `play-6-music.wav` | "Play 6 Music" | `play_live_radio` | `bbc_6music` |
| `play-world-service.wav` | "Play the World Service" | `play_live_radio` | `bbc_world_service` |
| `play-asian-network.wav` | "Play the Asian Network" | `play_live_radio` | `bbc_asian_network` |

## Live radio — conversational wrappings (`sounds/live-radio/`)

| File | Utterance | Expected tool | Expected entity |
|------|-----------|---------------|-----------------|
| `can-you-put-on-radio-4.wav` | "Can you put on Radio 4, please" | `play_live_radio` | `bbc_radio_fourfm` |
| `i-want-to-listen-to-6-music.wav` | "I want to listen to 6 Music" | `play_live_radio` | `bbc_6music` |
| `stick-on-radio-2.wav` | "Stick on Radio 2" | `play_live_radio` | `bbc_radio_two` |
| `put-the-world-service-on.wav` | "Put the World Service on" | `play_live_radio` | `bbc_world_service` |

## Live radio — alias variants (`sounds/live-radio/`)

| File | Utterance | Expected tool | Expected entity |
|------|-----------|---------------|-----------------|
| `radio-four.wav` | "Radio Four" | `play_live_radio` | `bbc_radio_fourfm` |
| `bbc-radio-4.wav` | "BBC Radio 4" | `play_live_radio` | `bbc_radio_fourfm` |
| `radio-one.wav` | "Radio One" | `play_live_radio` | `bbc_radio_one` |
| `six-music.wav` | "Six Music" | `play_live_radio` | `bbc_6music` |

## Audio (`sounds/`)

Slice 3 unified `play_podcast` and `play_programme` into a single `play_audio`
tool. The voice layer no longer picks a tier — `entity` is the heard name
string and the resolver decides whether the request short-circuits on Tier 1
or falls through to Tier 3.

`expected_tier` is informational at the manifest level; it is the resolver
outcome that the merged search should produce given today's curated catalog.

### Curated brands — expected to short-circuit on Tier 1 RSS

| File | Utterance | Expected tool | Expected entity | Expected tier |
|------|-----------|---------------|-----------------|---------------|
| `play-desert-island-discs.wav` | "Play Desert Island Discs" | `play_audio` | `Desert Island Discs` | `tier1` |
| `put-on-in-our-time.wav` | "Put on In Our Time" | `play_audio` | `In Our Time` | `tier1` |
| `play-in-our-time.wav` | "Play In Our Time" | `play_audio` | `In Our Time` | `tier1` |
| `play-womens-hour.wav` | "Play Woman's Hour" | `play_audio` | `Woman's Hour` | `tier1` |
| `play-today.wav` | "Play the Today programme" | `play_audio` | `Today` | `tier3` (RSS removed 2026-05-06) |
| `play-more-or-less.wav` | "Play More or Less" | `play_audio` | `More or Less` | `tier3` (RSS removed 2026-05-06) |
| `play-from-our-own-correspondent.wav` | "Play From Our Own Correspondent" | `play_audio` | `From Our Own Correspondent` | `tier3` (RSS removed 2026-05-06) |

### Non-curated brands — expected to fall through to Tier 3 ARIA browser search

| File | Utterance | Expected tool | Expected entity | Expected tier |
|------|-----------|---------------|-----------------|---------------|
| `play-start-the-week.wav` | "Play Start the Week" | `play_audio` | `Start the Week` | `tier3` |
| `play-the-archers.wav` | "Play The Archers" | `play_audio` | `The Archers` | `tier3` |
| `play-the-food-chain.wav` | "Play the food chain" | `play_audio` | `The Food Chain` | `tier3` |
| `play-the-kitchen-cabinet.wav` | "Play the kitchen cabinet" | `play_audio` | `The Kitchen Cabinet` | `tier1` (RSS-promoted at merge) |
| `play-pm.wav` | "Play PM" | `play_audio` | `PM` | `tier3` (no RSS feed) |
| `play-the-food-program.wav` | "Play the food program" | `play_audio` | `The Food Program` | `tier3` |

## Playback control (`sounds/playback-control/`)

| File | Utterance | Expected tool | Expected action |
|------|-----------|---------------|-----------------|
| `pause.wav` | "Pause" | `playback_control` | `pause` |
| `stop.wav` | "Stop" | `playback_control` | `stop` |
| `resume.wav` | "Resume" | `playback_control` | `resume` |
| `louder.wav` | "Louder" | `playback_control` | `volume_up` |
| `turn-it-up.wav` | "Turn it up" | `playback_control` | `volume_up` |
| `turn-it-down.wav` | "Turn it down" | `playback_control` | `volume_down` |
| `quieter.wav` | "Quieter" | `playback_control` | `volume_down` |
| `next.wav` | "Next" | `playback_control` | `next` |

## Now playing (`sounds/now-playing/`)

| File | Utterance | Expected tool |
|------|-----------|---------------|
| `whats-playing.wav` | "What's playing" | `now_playing` |
| `what-am-i-listening-to.wav` | "What am I listening to" | `now_playing` |
| `whats-on.wav` | "What's on" | `now_playing` |

## Spotify (`sounds/`)

The `play_spotify` tool takes a free-text search query. `entity` is the query
the LLM is expected to extract from the utterance — filler words and
"on Spotify" stripped. The search runs against albums + playlists only
(single-track playback is out of scope for this slice).

| File | Utterance | Expected tool | Expected entity (query) |
|------|-----------|---------------|-------------------------|
| `play-charli-xcx-on-spotify.wav` | "Play Charli XCX on Spotify" | `play_spotify` | `Charli XCX` |
| `hey-jarvis-play-charli-xcx-on-spotify.wav` | "Hey Jarvis, play Charli XCX on Spotify" | `play_spotify` | `Charli XCX` |
| `play-a-ha-on-spotify.wav` | "Play a-ha on Spotify" | `play_spotify` | `a-ha` |
| `play-the-weeknd-on-spotify.wav` | "Play The Weeknd on Spotify" | `play_spotify` | `The Weeknd` |
| `play-daily-mix-one-on-spotify.wav` | "Play Daily Mix 1 on Spotify" | `play_spotify` | `Daily Mix 1` |
| `play-release-radar-on-spotify.wav` | "Play Release Radar on Spotify" | `play_spotify` | `Release Radar` |
| `play-the-playlist-called-daily-mix-2-on-spotify.wav` | "Play the playlist called Daily Mix 2 on Spotify" | `play_spotify` | `Daily Mix 2` |
| `hey-jarvis-play-spotify.wav` | "Hey Jarvis, play Spotify" | `play_spotify` | _(unresolvable — no extractable query)_ |

## Search (`sounds/search/`)

| File | Utterance | Expected tool | Expected entity (query) |
|------|-----------|---------------|-------------------------|
| `search-for-nature-programmes.wav` | "Search for nature programmes" | `search` | `nature programmes` |
| `find-documentaries-about-space.wav` | "Find documentaries about space" | `search` | `documentaries about space` |

## Unresolvable (`sounds/unresolvable/`)

Negative cases: either no tool fits, or the tool fits but the entity can't be
resolved. `radiobox-voice` SHALL return a typed error for each.

| File | Utterance | Expected outcome |
|------|-----------|------------------|
| `play-station-xyzzy.wav` | "Play Station Xyzzy" | `play_live_radio` picked, unresolved station error |
| `whats-the-weather-tomorrow.wav` | "What's the weather tomorrow" | no tool matches (or `now_playing` misfire — recorded either way) |
| `set-a-timer-for-10-minutes.wav` | "Set a timer for 10 minutes" | no tool matches |
