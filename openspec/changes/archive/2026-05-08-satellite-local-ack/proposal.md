## Why

Today the wakeword loop plays a `boop` earcon on wake-detect, then VAD-endpoints the capture, then uploads the WAV to `/listen`, and the orchestrator dispatches a random ack phrase ("Right you are" / "Aye, alright" / "Will do") through Piper as a parallel `tokio::spawn`. Piper renders the phrase and streams it back to the Pi for playback. The ack itself is the right idea — it tells the user "I heard you" within the silent gap before `voice.intent` finishes — but routing it through orchestrator → Piper → network → Pi costs ~1–1.5 s on every turn, which is most of what the ack was supposed to mask.

Phase 3 (Pi as a Podman/Quadlet target) is the right moment to push this acknowledgement down to the satellite where it belongs: the satellite already owns the ALSA path, already knows when speech ends (the VAD endpoint signal added in `wake-vad-endpoint`), and already plays the wake earcon locally. With the ack landing within ~200 ms of speech end, the wake earcon becomes redundant — two cues so close together feel cluttered, and one "Right you are" already conveys "wake heard + command heard". A small build-time bake step using the existing Piper voice (`en_GB-northern_english_male-medium` from `tts/Containerfile`) lets us pre-render the closed phrase set with no runtime cost and no voice drift between baked and live phrases.

## What Changes

- **NEW** build-time bake step (`make canned`) that runs the existing Piper image stage from `tts/Containerfile` to render a closed set of canned phrases into committed WAVs under `sounds/canned/`. Phrases are listed in a single `sounds/canned/manifest.toml` (phrase id → text). Re-baking is deterministic from a fresh checkout, no Pi or running service required.
- **NEW** initial phrase set baked at first invocation:
  - acks: `right_you_are`, `aye_alright`, `will_do`
  - searching marker: `searching`
  - playback verbs: `stopped`, `paused`, `resumed`
  - live-station confirms (10): `playing_radio_1`, `playing_radio_2`, `playing_radio_3`, `playing_radio_4`, `playing_radio_4_extra`, `playing_radio_5_live`, `playing_radio_5_live_sports_extra`, `playing_radio_6_music`, `playing_asian_network`, `playing_1xtra`
- **MODIFIED** `satellite/Containerfile` ships `sounds/canned/` inside the satellite image so the WAVs are present alongside the existing wake fixtures.
- **MODIFIED** `satellite/src/wakeword.py`: when the VAD-endpointed capture loop terminates with speech detected, the satellite SHALL pick a random ack WAV and play it through the same ALSA path the wake earcon uses today (`plug_C50` alias). The `/listen` upload runs in parallel and does not block on ack playback completion.
- **BREAKING** the wake-detect earcon is retired. The satellite SHALL NOT play any cue on wake detection; the post-VAD canned ack now serves both "wake heard" and "command heard" roles. Existing `sounds/wake-*.wav` files remain in the repo (out of the active path) so we can revert without re-recording.
- **MODIFIED** `crates/radiobox-orchestrator/src/http.rs:411-421`: delete the `ACK_PHRASES` `tokio::spawn` block. The satellite owns the ack from now on; the orchestrator's only TTS responsibility is the post-resolution confirmation/error speech.
- **OUT OF SCOPE** orchestrator-side short-circuit for the live-station and verb confirms. The pre-rendered WAVs are baked in this change but `speak_confirm` continues to call Piper at runtime. A follow-up change can wire the orchestrator (or satellite) to play the canned WAV when `confirmation` matches a known phrase id, saving another ~1 s on `orch.tts.confirm` for the closed set. Programme confirmations always go through Piper because the title is dynamic.
- **OUT OF SCOPE** any change to `voice.intent` itself: closed-set fast path (Moonshine + regex), Ollama keep-alive fix, model-size change. Tracked separately.

## Capabilities

### New Capabilities
None. The build-time bake is build process, not runtime behaviour.

### Modified Capabilities
- `wake-word-loop`: the earcon-on-wake-detect requirement is retired and replaced with a post-VAD canned-ack requirement. The capture-window requirement loses its earcon-completion ordering ("capture begins strictly after the earcon finishes") because there is no longer an earcon to wait for. Fixture-mode and live-mode E2E scenarios update accordingly.

## Impact

- **Code:**
  - `sounds/canned/` — new directory with committed WAVs and `manifest.toml` (~14 phrases × ~30 KB ≈ 0.5 MB)
  - `Makefile` (or `scripts/bake-canned.sh`) — new `canned` target that drives `tts/Containerfile`'s builder stage
  - `satellite/src/wakeword.py` — delete earcon-on-wake call, add post-VAD canned-ack playback (~30 lines)
  - `satellite/Containerfile` — `COPY sounds/canned/ ...` into the image
  - `crates/radiobox-orchestrator/src/http.rs` — delete the `ACK_PHRASES` block (~10 lines)
  - `satellite/tests/test_wakeword_vad.py` — extend to assert canned ack plays on speech detected, not on wake-detect
- **Specs:** delta against `wake-word-loop` covering earcon retirement and canned-ack semantics.
- **APIs / external surface:** no change. `/listen` contract is unchanged; the orchestrator's response envelope is unchanged.
- **Phase / deployment target:** Phase 3 (Pi Podman/Quadlet). Affects the satellite image and the orchestrator image. Standard deploy via the existing Pi pipeline.
- **Tier touch:** none. Tiers 1/2/3 are upstream of this change.
- **Tests / fixtures:** the existing wake fixtures continue to drive the loop; the assertion target shifts from "earcon played pre-capture" to "ack played post-capture".
- **Risks:** false wake without speech now produces silence instead of a boop; mitigated by the existing VAD no-speech bail-out (1500 ms) and the `wake.dispatch` span which records the event regardless.
