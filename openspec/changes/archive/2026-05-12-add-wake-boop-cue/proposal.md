## Why

Wake-word detection has inherent latency (~150–400 ms past the end of "Hey Jarvis" before OpenWakeWord's confidence crosses threshold). Because the wakeword loop today opens the audio capture *only after* the detector fires, any speech the user emits during that latency window is discarded — typically the first word of the command. Recent ASR logs show clipped utterances like `"radio 4."` for "Play Radio 4" and `"2345."` for "set timer for 23:45". Phase 3 / Slice 9 of the wake-word loop is the right place to fix this before the ReSpeaker XVF3800 hardware arrives and we start tuning for the real mic.

Two viable fixes were considered:
1. Prepend a pre-roll deque (~300 ms) of audio that was captured *before* the wake fired.
2. Insert a short audible cue ("boop") between wake and capture so the user has an explicit signal to start speaking. This is the established Alexa/Google-Home UX.

Option 2 was chosen: zero risk of capturing speaker-leak in the pre-roll window, recognisable UX, and the only cost (~150 ms of fixed cue latency before the user speaks) is offset by clean captured audio.

## What Changes

- The wakeword satellite SHALL play a short non-speech cue ("boop") immediately after `/listening/start` is acknowledged (in `alsa` mode) and immediately before VAD-endpointed capture opens. The boop SHALL be blocking — capture does not begin until the cue has finished — so the cue itself never bleeds into the captured WAV.
- A new canned cue asset `sounds/canned/boop.wav` SHALL be committed to the repository, reproducible from a small generator script (`scripts/gen-boop.py`), and registered in `sounds/canned/manifest.toml` under a new `[cues]` section that the existing canned-WAV loader picks up.
- The existing post-capture canned ack ("Right you are." / "Aye, alright." / "Will do.") SHALL be preserved unchanged and SHALL continue to fire concurrently with the `/listen` upload + ASR call (no serialization regression introduced by the boop).
- Fixture input mode (`RADIOBOX_WAKE_INPUT=fixture`) SHALL NOT play the boop, preserving the existing self-contained satellite unit tests.
- Rollout is unconditional — no env flag. Pi and UTM share the new behaviour.

## Capabilities

### New Capabilities

(none — the cue is a behaviour change to an existing capability, not a new cross-cutting concern)

### Modified Capabilities

- `wake-word-loop`: The "Wake event triggers a VAD-endpointed capture" requirement explicitly stipulates "there is no audible cue between wake-detect and capture start"; this proposal inverts that stipulation for `alsa` mode and adds a requirement governing the cue asset, blocking semantics, and fixture-mode exemption. The "Canned ack phrase set is reproducibly baked at build time" requirement gains an exemption for `[cues]` entries that are tone assets, not Piper-rendered phrases.

## Impact

- **Code:** `satellite/src/wakeword.py` — new `play_boop_blocking()` helper reusing `_play_wav_blocking`; one new call site in `run_loop` between `/listening/start` and `vad_endpointed_capture`.
- **Assets:** `sounds/canned/boop.wav` (committed binary), `scripts/gen-boop.py` (numpy + wave generator), `sounds/canned/manifest.toml` (new `[cues]` section).
- **Tests:** new satellite test asserting ordering: boop completes before capture begins; ack and dispatch remain concurrent post-capture.
- **Deployment targets:** Pi (production) and UTM (laptop dev mirror) — both pick up the new asset and code via the existing satellite container build and roll-out (`make deploy-pi` / `make deploy-utm`).
- **Latency budget:** Adds ~150 ms fixed cue duration before the user starts speaking. Net UX win: recovers the clipped first word, which today forces users to repeat themselves. Tracked alongside the canned-confirm short-circuit work in the existing latency thread.
- **Risk:** Tone bleed into capture if the audio device is slow to drain. Mitigation: blocking playback via `sd.wait()` (already used by `_play_wav_blocking`) ensures the device buffer is empty before capture opens. The boop sink is the same `plug_C50`-aliased canned-ack sink already in use, so the three-sink layout (canned-ack / piper / resolver mpv) is unaffected.
