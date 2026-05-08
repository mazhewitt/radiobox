## 1. Phrase manifest and bake target [host]

- [x] 1.1 Create `sounds/canned/` directory and `sounds/canned/manifest.toml` with the initial 17 phrases (3 acks, `searching`, 3 playback verbs, 10 live-station confirms). Group under `[acks]`, `[markers]`, `[playback]`, `[live_radio]` sections.
- [x] 1.2 Add `scripts/bake-canned.sh` that:
  - reads `sounds/canned/manifest.toml`
  - builds (or reuses cached) the `tts/Containerfile` builder stage as a podman image
  - for each phrase id, runs `piper --model <pinned voice> --output_file sounds/canned/<id>.wav` inside the container with the phrase text on stdin
  - asserts each output WAV has a valid RIFF header and is 16-bit PCM
  - is idempotent (re-running produces identical bytes given the same manifest)
- [x] 1.3 Wire `make canned` to invoke `scripts/bake-canned.sh`. Document in the project Makefile help that this target is for re-baking after manifest edits.
- [x] 1.4 Add `.gitignore` entries (or explicit `git add` rules) so `sounds/canned/*.wav` ARE committed but `sounds/canned/.tmp*` (or any intermediate files) are not.
- [x] 1.5 Run `make canned` once locally; commit the produced WAVs.
- [x] 1.6 Re-run `make canned` from a clean checkout on a different machine (or after `git clean -fdx sounds/canned/`); verify the produced WAVs are byte-identical to the committed ones (deterministic synthesis check from design Decision 3).

## 2. Satellite container ships canned phrases [satellite]

- [x] 2.1 Update `satellite/Containerfile` to `COPY sounds/canned/ /opt/radiobox/canned/` so the WAVs land in a known path inside the image.
- [x] 2.2 Verify on a built satellite image (`podman run --rm <image> ls /opt/radiobox/canned/`) that every WAV from the manifest is present.

## 3. Satellite plays canned ack on VAD endpoint [satellite]

- [x] 3.1 In `satellite/src/wakeword.py`, add a module-level loader that reads `sounds/canned/manifest.toml` (or `/opt/radiobox/canned/manifest.toml` inside the container — vendor it from the same path used by `COPY` in 2.1) at startup and builds an `acks: list[Path]` list of WAV paths from the `[acks]` section.
- [x] 3.2 Add a new `play_canned_ack()` helper modelled on the existing `play_earcon()` (sounddevice → aplay fallback, same `RADIOBOX_ACK_DEVICE` env override, same WARN-on-failure behaviour). Make it non-blocking: spawn it in a background thread (or `asyncio.to_thread`) so the caller does not wait.
- [x] 3.3 Inside `wake_detect_loop()`, after the `vad_endpointed_capture(...)` call, when `speech_seen=True` AND `no_speech_bailed=False` AND `captured` is non-empty, call `play_canned_ack()` BEFORE invoking `dispatch_async()`. The dispatch must NOT wait for ack playback.
- [x] 3.4 Confirm the no-speech / sub-threshold paths do NOT call `play_canned_ack()`.

## 4. Retire the wake earcon [satellite]

- [x] 4.1 Delete the `play_earcon(EARCON_PATH)` call site in `wake_detect_loop()` (currently `satellite/src/wakeword.py:414`).
- [x] 4.2 Delete `EARCON_PATH`, `EARCON_DEVICE`, and the `play_earcon()` function entirely. There are no other callers (confirm with `grep play_earcon satellite/`).
- [x] 4.3 Remove `RADIOBOX_WAKE_EARCON_PATH` and `RADIOBOX_WAKE_EARCON_DEVICE` from any environment file templates (`deploy/satellite/**`, `deploy/ansible/roles/env_rendering/templates/**`).
- [x] 4.4 Confirm `sounds/wake-*.wav` files remain in the repo (not deleted) — they are no longer copied into the active path but stay available for reverting.

## 5. Remove the orchestrator-side ack [orchestrator / mac-studio]

- [x] 5.1 Delete the `ACK_PHRASES` constant and the `tokio::spawn` block at `crates/radiobox-orchestrator/src/http.rs:411-421`.
- [x] 5.2 Confirm no other call sites reference `ACK_PHRASES` (`grep -rn ACK_PHRASES crates/`).
- [x] 5.3 Run the orchestrator unit tests (`cargo test -p radiobox-orchestrator`) and confirm none expected the ack-spawn behaviour.

## 6. Tests [satellite]

- [x] 6.1 Update `satellite/tests/test_wakeword_vad.py`: remove any assertion that the wake earcon plays before capture; add an assertion that on speech-detected, exactly one canned ack from `[acks]` was played, and on no-speech bail-out, none was played.
- [x] 6.2 Add a unit test that the canned-phrase loader reads the manifest and surfaces the `acks` list. Assert all listed WAV paths exist in the build (or that loader gracefully handles a missing path with a WARN diagnostic).
- [x] 6.3 Run the satellite test suite with `make test-local` (or the satellite-specific test command) — green run is a gate.

## 7. Spec sync and deployment [satellite, orchestrator]

- [x] 7.1 Build the satellite container image via the standard pipeline; deploy to the Pi via `UTM_VM_HOST=192.168.64.5 UTM_VM_USER=mazdahewitt make deploy-utm` (UTM smoke first) then the Pi-deploy flow per `deploy/satellite/**`.
- [x] 7.2 Build the orchestrator image with the `ACK_PHRASES` block removed; deploy.
- [x] 7.3 On the Pi: capture 5 fresh wake turns ("play radio four", "play in our time", "stop", "louder", "play 6 music") and inspect `radiobox.span/v1` lines.
- [x] 7.4 Verify perceived behaviour matches the spec: no boop on wake-detect, canned ack lands within ~200 ms of speech-end, dispatch proceeds in parallel, no orchestrator-side `ACK_PHRASES` call (`grep ACK_PHRASES` in `journalctl -u radiobox-orchestrator` returns nothing).
- [x] 7.5 Run `openspec validate satellite-local-ack` and confirm green; archive the change with `/opsx:archive` once verification passes.

## 8. Memory and follow-ups [host]

- [x] 8.1 Update memory `project_latency_observability.md` to note Gap A reduction (~1.5 s → ~0.2 s) and that the ack now fires from the satellite, not the orchestrator.
- [x] 8.2 Update design/Design.md and the sequence diagrams with the latest design
- [x] 8.3 Open a follow-up note (or new openspec change) for the orchestrator-side canned-confirm short-circuit (the deferred lever from proposal point 5).
