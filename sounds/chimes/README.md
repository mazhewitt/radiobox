# Timer chime WAVs

Audio files played via `RADIOBOX_CHIME_DEVICE` when a timer fires
(see `voice-timers/design.md` Decision 7).

## Files

- `timer-fire.wav` — default chime, played when a timer reaches zero.
  The satellite resolves this filename via `RADIOBOX_CHIME_FILE` (default
  `timer-fire.wav`) inside `RADIOBOX_CHIME_DIR` (default
  `/usr/share/radiobox/chimes/` in the satellite image).

## Required format

Match the existing canned-ack WAVs and the Pi audio chain:

- RIFF WAV
- 16 kHz sample rate (16000 Hz)
- 16-bit signed PCM, little-endian
- Mono (1 channel)
- ≤ 60 seconds (the satellite enforces a hard 60s auto-silence anyway,
  so longer files are simply truncated at playback time)

Verify with `file <name>.wav` — output should match
`RIFF (little-endian) data, WAVE audio, Microsoft PCM, 16 bit, mono 16000 Hz`.

## Swapping the chime

Drop a new `*.wav` in here and either rename it `timer-fire.wav` (default
filename) or set `RADIOBOX_CHIME_FILE=<your-name>.wav` per-host via the
inventory. No rebuild of the canned-ack pipeline is required — chimes are
not Piper-synthesised.
