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

## Podcasts (`sounds/podcasts/`)

| File | Utterance | Expected tool | Expected entity |
|------|-----------|---------------|-----------------|
| `play-desert-island-discs.wav` | "Play Desert Island Discs" | `play_podcast` | `b006qnmr` |
| `put-on-in-our-time.wav` | "Put on In Our Time" | `play_podcast` | `b006qykl` |
| `play-womens-hour.wav` | "Play Woman's Hour" | `play_podcast` | `b006qpgr` |
| `play-today.wav` | "Play the Today programme" | `play_podcast` | `b006qj9z` |
| `play-more-or-less.wav` | "Play More or Less" | `play_podcast` | `b006qshd` |
| `play-fooc.wav` | "Play From Our Own Correspondent" | `play_podcast` | `b006qjlq` |

## Programmes — on-demand, non-podcast (`sounds/programmes/`)

These currently resolve as free-text programme requests — the orchestrator
falls through to Tier-3 search. Canonical IDs TBD when programme mappings are
added.

| File | Utterance | Expected tool | Expected entity |
|------|-----------|---------------|-----------------|
| `play-start-the-week.wav` | "Play Start the Week" | `play_programme` | (free text) `Start the Week` |
| `play-the-archers.wav` | "Play The Archers" | `play_programme` | (free text) `The Archers` |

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
