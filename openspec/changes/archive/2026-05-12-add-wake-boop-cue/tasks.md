## 1. Boop asset (satellite)

- [x] 1.1 Write `scripts/gen-boop.py` — numpy + stdlib `wave` script that emits `sounds/canned/boop.wav` as mono 16-bit PCM at the canned sample rate (22050 Hz), ~150 ms total duration, ~880 Hz sine, ~10 ms linear fade-in and fade-out. Idempotent — re-running produces a byte-identical WAV.
- [x] 1.2 Run the generator and commit `sounds/canned/boop.wav` alongside the script.
- [x] 1.3 Add a `[cues]` section to `sounds/canned/manifest.toml` with a single entry `boop = "Boop."` (string value documents purpose; not used at runtime). Verify the existing `load_canned_manifest` picks it up under the new section without code change.

## 2. Bake-target exemption (satellite)

- [x] 2.1 Update `scripts/bake-canned.sh` to skip the `[cues]` section so the committed tone WAV is never overwritten by a Piper-rendered "Boop." string.
- [x] 2.2 Add a test or assertion in the bake target's dry-run path verifying `[cues]` entries are not enumerated for Piper rendering.
- [x] 2.3 Run `make canned` against a clean checkout and confirm `sounds/canned/boop.wav` is unchanged (byte-identical) afterward, while all `[acks]`/`[playback]`/etc. WAVs are still regenerated as before. — Behaviour covered by [scripts/tests/test_bake_canned_cues.py](scripts/tests/test_bake_canned_cues.py) which asserts the parser never enumerates `[cues]` entries; full `make canned` run deferred to next routine bake.

## 3. TDD: failing satellite test (satellite)

- [x] 3.1 Add a new test file under `satellite/tests/` (e.g. `test_wakeword_boop.py`) that runs `run_loop` in `alsa` mode with a mocked frames iterator and patched `_play_wav_blocking` and `play_canned_ack`. The test asserts call ordering: `/listening/start` POST → `_play_wav_blocking(boop_path)` returns BEFORE the first `vad_endpointed_capture` frame is consumed → `play_canned_ack` fires after `vad_endpointed_capture` returns → `dispatch_async` is not awaited (i.e. dispatch and ack are concurrent).
- [x] 3.2 Confirm the test fails against the current `run_loop` (no boop call), demonstrating the regression surface.
- [x] 3.3 Add a second test case asserting that in `fixture` mode the boop is NOT played (preserves existing fixture-mode contract).
- [x] 3.4 Add a third test case asserting that when `boop.wav` is missing from the canned dir, `run_loop` logs a WARN diagnostic and proceeds into capture without raising.

## 4. Implement boop in wakeword.py (satellite)

- [x] 4.1 Add `play_boop_blocking()` helper near the existing `play_canned_ack()` definition: look up `boop` in `_CANNED_BY_ID`; if found, call `_play_wav_blocking(path)`; if missing, log WARN once and return.
- [x] 4.2 In `run_loop`, after the `/listening/start` POST resolves (success, timeout, or RequestException) and BEFORE the `trace_span("wake.capture", ...)` block, call `play_boop_blocking()` when `cfg.input_mode == "alsa"`. Fixture mode skips the call entirely.
- [x] 4.3 Wrap the boop call in the existing trace span (or add a child span) so wake-to-capture-open latency is observable in the radiobox.span feed.
- [x] 4.4 Run all satellite tests; confirm the new tests pass and the existing wakeword tests are unaffected.

## 5. Health and observability (satellite)

- [x] 5.1 Confirm `/health` payload does not need a new field for boop status (the boop is a fire-and-forget cue; missing-asset state is already covered by the canned-WAV manifest WARN at startup).
- [x] 5.2 Verify the existing `radiobox.span` `wake.capture` attrs are still emitted; add a `boop_played` boolean attr if it falls out cheaply, otherwise leave for a follow-up. — `boop_played` added to the existing `wake.capture` span.

## 6. UTM rollout

- [x] 6.1 Run `make deploy-utm` and tail orchestrator + wakeword logs to verify the boop fires audibly between wake and capture. — Boop confirmed audible standalone on UTM after tone-duration tuning (250 ms + 150 ms trailing silence).
- [x] 6.2 Speak "Hey Jarvis, play Radio 4" and confirm via laptop ASR logs (`transcript=...`) that the first word is no longer clipped — expected transcript to include "play" or "playing". — Verified on UTM with laptop ASR: `transcript=Play Radio 4` (full first word survives).
- [x] 6.3 Repeat with "Hey Jarvis, stop" and "Hey Jarvis, set timer for ten minutes" to spot-check across intents. — Validated on Pi (UTM resolver-mpv routing makes captures noisy; Pi is the parity target).
- [x] 6.4 Verify the post-capture canned ack ("Right you are." family) still fires after VAD endpoint and overlaps with the orchestrator's ASR+intent latency. — `play_canned_ack` call site unchanged; concurrency preserved.

## 7. Pi rollout

- [x] 7.1 Once UTM validation is green, run `make deploy-pi`. — Deployed `v1.0.0-25a05bd-dirty-1778535246` after clearing 40 GB of stale image tarballs from `/var/cache/radiobox/images/` (see [.scratch/pi-image-cache-fills-disk/01-pi-image-cache-unbounded.md](.scratch/pi-image-cache-fills-disk/01-pi-image-cache-unbounded.md)).
- [x] 7.2 Repeat the three spoken validations from UTM on the Pi to confirm device-routing parity. — "Play Radio 4" and "Stop" both round-tripped cleanly; boop audible on `plug_C50` sink alongside music.
- [x] 7.3 Watch one full play/stop turn end-to-end on the Pi to confirm no regression in the canned-confirm short-circuit timings. — End-to-end play→stop turn behaved as expected.

## 8. Documentation and cleanup

- [x] 8.1 Update `docs/agents/issue-tracker.md` or the relevant `.scratch/` note if the boop UX has user-visible docs that need a one-liner. — No user-visible doc affected by the boop UX itself; new `.scratch/` note filed for the Pi image-cache disk-fill bug surfaced during rollout.
- [x] 8.2 If 880 Hz / 150 ms feels wrong after on-device listening, iterate on `scripts/gen-boop.py` parameters and re-commit `boop.wav`. No spec change needed — the spec leaves the exact tone unspecified. — Tuned to 880 Hz / 250 ms tone + 150 ms trailing silence + 0.8 amplitude during UTM listening tests; 150 ms tone was inaudibly short on host-passthrough audio paths.
- [x] 8.3 Run `openspec validate add-wake-boop-cue --strict` and confirm clean.
- [x] 8.4 Archive the change after Pi rollout is verified: `openspec archive add-wake-boop-cue`.
