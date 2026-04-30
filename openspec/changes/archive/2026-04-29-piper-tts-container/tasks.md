## 1. Piper service scaffold (laptop)

- [x] 1.1 Create a `tts/` service directory with a minimal HTTP wrapper for `GET /health` and `POST /speak`.
- [x] 1.2 Define the `/speak` request and response shapes, including typed errors for validation, missing model, synthesis failure, missing audio backend, playback failure, and internal errors.
- [x] 1.3 Enforce input limits: non-empty text, maximum text length, request timeout, and no shell interpolation of user text.
- [x] 1.4 Implement `RADIOBOX_TTS_AUDIO_OUT=alsa|null` handling and make `null` mode run synthesis without requiring audible playback.
- [x] 1.5 Add unit tests for validation, health response shape, successful speak invocation, null-audio behavior, and typed failure mapping.

## 2. Piper image and model packaging (laptop)

- [x] 2.1 Add `tts/Containerfile` that installs the Piper runtime, playback tooling needed by the wrapper, and the HTTP wrapper.
- [x] 2.2 Choose and pin one default English Piper voice model; document its source, size, and path in the Containerfile comments.
- [x] 2.3 Add a build-time check that fails if the Piper runtime or configured model path is missing.
- [x] 2.4 Add `.dockerignore` for the TTS build context.
- [x] 2.5 Add `deploy/satellite/build-and-push-piper.sh` mirroring the resolver/orchestrator build-load flow and recording `PIPER_IMAGE_TAG` in `resolver/.env`.
- [x] 2.6 Build the image locally and verify `GET /health` works under `podman run` with `RADIOBOX_TTS_AUDIO_OUT=null`.

## 3. Orchestrator TTS client (laptop)

- [x] 3.1 Extend `crates/radiobox-orchestrator/src/config.rs` with `RADIOBOX_TTS_URL`, `RADIOBOX_TTS_ENABLED`, and a conservative default timeout.
- [x] 3.2 Add `crates/radiobox-orchestrator/src/tts.rs` with `speak(config, text)`, `health(config)`, typed `TtsError`, and response structs.
- [x] 3.3 Update `ServerState` and `/health` to include a cached `tts` dependency object without changing `/health`'s HTTP 200 behavior.
- [x] 3.4 Add unit tests for TTS client success, unreachable service, non-2xx typed error parsing, disabled mode, and health mapping.
- [x] 3.5 Run `cargo test -p radiobox-orchestrator tts` and fix failures.

## 4. Voice bridge behavior (laptop)

- [x] 4.1 Refactor `/listen` and `/say` execution so TTS confirmations/errors can be attached without changing direct `/mcp/tools/*` behavior.
- [x] 4.2 For play commands, speak a concise confirmation before resolver `/play` when `RADIOBOX_TTS_ENABLED=true`.
- [x] 4.3 For pause, stop, now-playing, search, and typed error paths, speak a concise post-action or error message when enabled.
- [x] 4.4 Add `result.tts` diagnostics when TTS is attempted; ensure TTS confirmation failure does not fail an otherwise successful command.
- [x] 4.5 Add contract tests proving direct MCP tool calls do not call TTS even when `RADIOBOX_TTS_ENABLED=true`.
- [x] 4.6 Update `/listen` and `/say` tests to assert no `stream_url`, resolver-owned playback state remains present, and TTS diagnostics appear only when enabled/attempted.

## 5. Quadlet and provisioning (satellite/vm)

- [x] 5.1 Add `deploy/satellite/quadlets/radiobox-piper.container` with `Network=host`, loopback-bound service config, `EnvironmentFile=/etc/radiobox/piper.env`, `AddDevice=/dev/snd`, `Pull=never`, and `PodmanArgs=--replace`.
- [x] 5.2 Update `deploy/satellite/provision-guest.sh` to load `PIPER_IMAGE_TAG`, require the image on the guest, write `/etc/radiobox/piper.env`, install the Quadlet, and enable/start `radiobox-piper.service`.
- [x] 5.3 Reuse the existing ALSA detection to set `RADIOBOX_TTS_AUDIO_OUT=alsa` when `/dev/snd/controlC0` exists and `null` otherwise.
- [x] 5.4 Update `radiobox-orchestrator.container` and `/etc/radiobox/orchestrator.env` generation with `RADIOBOX_TTS_URL` and `RADIOBOX_TTS_ENABLED`.
- [x] 5.5 Ensure setup is idempotent: unchanged Piper env/Quadlet files do not restart the service.
- [x] 5.6 Update `deploy/satellite/README.md` with the TTS service, env knobs, build/push command, and audible/null validation expectations.

## 6. Verifier probes (satellite/vm)

- [x] 6.1 Update `deploy/satellite/verify.sh` to include Piper image ref checks in the canonical Quadlet source probe.
- [x] 6.2 Add probes for `radiobox-piper.service` active, Quadlet generated, loopback `/health` reachable, and LAN `/health` unreachable.
- [x] 6.3 Add probes for `/dev/snd` passthrough and `RADIOBOX_TTS_AUDIO_OUT` matching the detected guest audio backend.
- [x] 6.4 Add a `/speak` smoke probe with a short phrase and print measured `duration_ms` or wall-clock latency.
- [x] 6.5 Add an orchestrator `/health` probe assertion that includes the `tts` dependency object.
- [x] 6.6 Add verifier failure messages pointing at `journalctl -u radiobox-piper.service -n 50 --no-pager` and `podman logs radiobox-piper`.

## 7. Integration validation (vm)

- [x] 7.1 Run `deploy/satellite/build-and-push-piper.sh` against the dev VM and confirm the guest has the Piper image.
- [x] 7.2 Run `deploy/satellite/setup.sh` and confirm `radiobox-piper.service` starts.
- [x] 7.3 Run `bash deploy/satellite/verify.sh` and confirm all Piper, orchestrator, resolver, and network probes pass.
- [x] 7.4 From the guest, call `POST /speak` directly and capture latency plus audio-output mode.
- [x] 7.5 From the laptop, call `radiobox say "play Radio 4"` with TTS enabled and confirm the spoken confirmation precedes resolver playback.
- [x] 7.6 Exercise an error path such as `radiobox say "play Station Xyzzy"` and confirm the JSON error remains primary while TTS speaks/logs a safe error message.
- [x] 7.7 Repeat one validation with `RADIOBOX_TTS_ENABLED=false` to confirm JSON-only voice behavior still works.

## 8. Final checks and docs (laptop)

- [x] 8.1 Run `cargo test -p radiobox-orchestrator`.
- [x] 8.2 Run the TTS service unit tests.
- [x] 8.3 Run any shellcheck or existing deploy-script lint checks used in this repo.
- [x] 8.4 Update `TODO.md` Slice 8 status with implementation and live-validation results.
- [x] 8.5 Update `DESIGN.md` current-state/gaps sections to reflect that Piper TTS is containerised and voice endpoints can speak locally.
- [x] 8.6 Run `openspec status --change piper-tts-container` and confirm the change is apply-ready before implementation sign-off.
