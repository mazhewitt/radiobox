# Test audio corpus

Recordings used by the `radiobox-voice` evaluation harness to measure how well
Gemma 4 E4B-it interprets real spoken commands.

## Required audio format

Every WAV file in this corpus MUST be:

- **RIFF WAV**
- **Sample rate:** 16 kHz (16000 Hz)
- **Bit depth:** 16-bit signed PCM, little-endian
- **Channels:** mono (1 channel)
- **Duration:** 1–5 seconds per utterance
- **Level:** peak-normalised, no clipping
- **Background:** clean baseline — quiet room, minimal HVAC/typing/traffic

16 kHz is the canonical target. Gemma's encoder also accepts 44.1 kHz as a
fallback, but the corpus is 16 kHz so results are comparable file-to-file.

### Converting to the required format

```sh
# macOS (built-in)
afconvert -f WAVE -d LEI16@16000 -c 1 input.wav output.wav

# ffmpeg (anywhere)
ffmpeg -i input.wav -ar 16000 -ac 1 -sample_fmt s16 output.wav
```

### Verifying a file

```sh
afinfo output.wav        # macOS — look for "16000 Hz", "1 ch", "16-bit"
ffprobe output.wav       # anywhere — same fields, different layout
```

## Naming convention

```
sounds/<short-kebab-name>.wav
```

One file per utterance, flat directory, kebab-case. Tool/category is kept in
`manifest.toml` — not encoded in the path. Examples:

- `sounds/play-radio-4.wav`
- `sounds/radio-four.wav`
- `sounds/play-desert-island-discs.wav`
- `sounds/pause.wav`
- `sounds/play-station-xyzzy.wav`

Optional noisy variants go under `sounds/noisy/...` later — keep the baseline
set quiet.

## Source of truth

See [`PHRASES.md`](PHRASES.md) for the full list of utterances to record, with
each utterance's expected tool call and entity.

See [`manifest.toml`](manifest.toml) for the machine-readable mapping used by
the evaluation harness (generated once recordings exist).

## Follow-up reply fixtures (`sounds/followup-*.wav`)

Replies spoken INTO an open follow-up window (no wake word). Used by
`deploy/satellite/tests/follow-up-clarify-e2e.sh` and
`deploy/satellite/tests/episode-offer-e2e.sh`. `followup-yes.wav` was
synthesised with the VM's Piper voice (`en_GB-northern_english_male-medium`)
and resampled to 16 kHz mono, 250 ms lead-in / 300 ms tail, because no human
recording of a bare "yes" existed; replace it with a real recording when one is
made.

## Episode-stepping fixtures (`sounds/play-the-previous-more-or-less.wav` &c.)

The five stepping utterances added by openspec change `bbc-episode-stepping`
(`play-the-previous-more-or-less`, `play-last-saturdays-more-or-less`,
`play-more-or-less-from-yesterday`, `play-the-next-more-or-less`,
`play-the-one-before`) were Piper-synthesised the same way `followup-yes.wav`
was — the `tts/Containerfile` image (`en_GB-northern_english_male-medium`,
`--noise_scale 0 --noise_w 0 --length_scale 1.0`), then 250 ms lead-in /
300 ms tail and 16 kHz mono s16 via ffmpeg. The four rows that NAME the
programme carry the expected `episode` selector token; the bare
`play-the-one-before` row expects `playback_control` / `previous`, because on
the voice path (the only path the eval harness runs) that is what the model
produces — in production the phrase never reaches the model at all, it is
claimed by `BbcSkill`'s regex.

## Topic-and-list fixtures (`sounds/play-the-more-or-less-about-card-shuffles.wav` &c.)
The four utterances added by openspec change `bbc-episode-topic-and-list`
(`play-the-more-or-less-about-card-shuffles`,
`play-the-one-with-the-seagulls-on-more-or-less`,
`what-other-more-or-less-episodes-are-there`,
`what-more-or-less-episodes-havent-i-heard`) and the two follow-up replies
`followup-the-first-one.wav` / `followup-the-second-one.wav` (spoken into the
three-candidate window by `deploy/satellite/tests/episode-topic-e2e.sh`) were
Piper-synthesised exactly like the stepping fixtures: the
`radiobox-canned-bake` image (`en_GB-northern_english_male-medium`,
`--noise_scale 0 --noise_w 0 --length_scale 1.0`), then
`ffmpeg -af "adelay=250|250,apad=pad_dur=0.3" -ar 16000 -ac 1 -sample_fmt s16`.
The two `play_audio` rows pin the verbatim topic selector (`about card
shuffles`, `with the seagulls`); the two questions expect `list_episodes`.
