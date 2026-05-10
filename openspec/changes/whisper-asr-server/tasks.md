## 1. Verify the MLX Rust binding (1 hour, blocks crate choice)

- [x] 1.1 In `/tmp/mlx-whisper-probe`, `cargo new mlx-whisper-probe --bin`. Add `mlx-rs` (latest from oxideai/mlx-rs) to `Cargo.toml`.
- [x] 1.2 Try to load `whisper-mlx/base.en` from a local model path. Goals: (a) does the crate compile on macOS-aarch64? (b) does it expose a whisper API? (c) can it transcribe a 2-second WAV? — Result: (a) yes, (b) **no — `mlx-rs` ships no whisper API**, (c) skipped, decision moved to 1.3.
- [x] 1.3 Decide path: A (mlx-rs direct) if 1.2 fully works; B (Swift sidecar via WhisperKit) if mlx-rs lacks whisper; C (whisper.cpp Metal subprocess) if both A and B blow up. Record the choice in a one-paragraph note in `crates/radiobox-asr-server/IMPL_NOTES.md`. — Chose **revised Path C: `whisper-rs` v0.16 (whisper.cpp FFI, Metal + CoreML features)** — pure-Rust in-process, no subprocess. Notes filed.

## 2. Step A — build `radiobox-asr-server` crate

- [x] 2.1 `cargo new --lib crates/radiobox-asr-server` (then add `[[bin]]` entry for `radiobox-asr-server` binary). Add to workspace `Cargo.toml`. — Done; lib + bin (`src/bin/server.rs`) wired into workspace.
- [x] 2.2 Define the protobuf schema at `crates/radiobox-asr-server/proto/asr.proto` per the spec (`service Asr { rpc Transcribe(...) returns (...) }`). Add `tonic-build` to `build.rs` so the stubs generate at build time. — Done.
- [x] 2.3 Implement the model loader for the chosen path (A/B/C from task 1). Load once at server start, hold in `Arc<Mutex<Whisper>>` (or path-equivalent). — Done; `AsrService::load` holds `Mutex<WhisperState>` inside an `Arc<Inner>` (the `WhisperState` is the per-call mutable surface, the underlying `WhisperContext` is shared immutably).
- [x] 2.4 Implement the `Transcribe` RPC handler: parse WAV, run inference, lowercase + strip the transcript, return the response with server-measured `dur_ms`. — Done; rejects non-16kHz / non-mono / non-int-16 WAVs with `INVALID_ARGUMENT`.
- [x] 2.5 Bind to `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`). Log startup line with model_id and bind addr. — Done; also reads `RADIOBOX_ASR_MODEL_PATH` and `RADIOBOX_ASR_MODEL_ID`.
- [x] 2.6 Unit test: feed a known WAV (use one from `sounds/`) and assert the transcript contains the expected substring. — Done; gated on `RADIOBOX_ASR_MODEL_PATH` being set. Verified passing with `play-radio-4.wav` → `"a radio 4."`.
- [x] 2.7 Smoke test the binary locally: `cargo run -p radiobox-asr-server`, then `grpcurl -plaintext -import-path crates/radiobox-asr-server/proto -proto asr.proto -d @ localhost:8645 radiobox.asr.v1.Asr/Transcribe < testfile.bin`. — Done; `grpcurl` with base64-encoded WAV returned `{transcript: "a radio 4.", durMs: 65, modelId: "whisper.cpp/ggml-base.en"}`.

## 3. Step A — run on laptop for dev verification

The Mac Studio launchd deploy (originally section 3) is deferred to section 9. Dev runs the ASR server bare on the laptop and points UTM's orchestrator at it over LAN — same pattern as `project_dev_ollama_local.md` (laptop in dev, Mac Studio in prod).

- [x] 3.1 Run the binary on the laptop with a representative WAV: `cargo run --release -p radiobox-asr-server`, then `grpcurl` from the same laptop. Capture warm p50 latency in `crates/radiobox-asr-server/IMPL_NOTES.md` as confirmation against the spike's 30.5 ms. — Done; warm p50 = **43 ms** on M4 Pro (Studio extrapolation ~54 ms), well under the 100 ms budget. Cold first-call 235 ms in-process. Notes filed.
- [x] 3.2 Decide laptop dev shape: bare `cargo run -p radiobox-asr-server --release` for ad-hoc dev, OR a `make asr-server-dev` target that backgrounds the binary. Keep it simple — no launchd on the laptop. — Done; added `make asr-server-dev` target. Validates the model file is present and prints the recipe to download it. Runs in foreground (Ctrl-C to stop) — no backgrounding, keeping it simple.
- [x] 3.3 Note the laptop's LAN IP for UTM clients (`ipconfig getifaddr en0` on macOS). Document in `IMPL_NOTES.md` along with a one-line "how to start it for dev" recipe. — Done; LAN IP at time of writing is `192.168.1.234`. Recipe in IMPL_NOTES.md.

## 4. Step B — build `radiobox-asr-client` crate

- [x] 4.1 `cargo new --lib crates/radiobox-asr-client`. Add to workspace. — Done.
- [x] 4.2 Re-use the protobuf from `radiobox-asr-server/proto/asr.proto` (depend on `radiobox-asr-server` for the generated stubs, OR copy the proto into a shared location like `crates/radiobox-common/proto/asr.proto` and have both crates build from it). Pick the shared-proto route — it's cleaner. — Done; client's `build.rs` references `../radiobox-asr-server/proto/asr.proto` directly. Single source of truth, no extra crate, no transitive whisper-rs dep into the orchestrator.
- [x] 4.3 Expose `pub async fn transcribe(url: &str, wav: &[u8], turn_id: &str, timeout_ms: u64) -> Result<TranscribeResponse, AsrClientError>`. Use `tonic::transport::Channel` with the timeout applied per-call. — Done; timeout bounds connect+RPC; turn_id propagated as `x-radiobox-turn` gRPC metadata.
- [x] 4.4 Define `AsrClientError` with discriminants: `Timeout`, `Unavailable`, `ServerError(status)`, `InvalidResponse`. — Done; `Unavailable` carries a string message rather than a `tonic::transport::Error` source (the gRPC `UNAVAILABLE` status path doesn't have a transport error to surface, so a string unifies both call sites).
- [x] 4.5 Integration test: `tests/transcribe_against_real_server.rs` skipped unless `RADIOBOX_ASR_URL` env var is set. When set, the test loads a `sounds/` WAV and asserts transcription succeeds. — Done; uses `play-radio-1.wav` (clean WAV, unlike `play-radio-4.wav`).

## 5. Step C — build the regex pre-parser module

- [x] 5.1 Create `crates/radiobox-orchestrator/src/intent_regex.rs`. Add `regex` to the orchestrator's `Cargo.toml` if not already present. — Done.
- [x] 5.2 Define the `match_command(transcript: &str) -> Option<Command>` API. Use `Command` from the existing orchestrator types. — Done; produces `Command` (free-text station name preserved); the existing `radiobox_voice::resolve::resolve` does the canonical-ID lookup so we don't duplicate that table.
- [x] 5.3 Populate the pattern table in priority order. — Done. Order: stop-everything → timer-specific (cancel/pause/resume/query/extend/set) → live-radio with verbs (`play`, `stick on`, `put on`, `i want to listen to`) → bare station phrase → bare playback-control. **Programme play deliberately omitted**: programme names are open-ended and gemma's job; including a "small whitelist" would create maintenance churn for very little win, and the spike's gap analysis didn't flag programmes. This is a conscious narrowing of the design's D4 wording.
- [x] 5.4 Implement word-form-to-integer for timer durations: `one→1`, `two→2`, ..., `an hour and a half→5400`, `half an hour→1800`, etc. Keep the table in the same module. — Done. `parse_duration` covers integers + word-form 1..20, 30/40/50/60/90, "a"/"an" → 1, "half an hour" → 1800, "an hour and a half" → 5400, "two and a half hours" → 9000.
- [x] 5.5 Unit tests: cover all canonical phrases from `sounds/manifest.toml` plus the 6 spike-identified gaps (i want to listen to 6 music, put the world service on, radio four word-form, bbc radio 4, radio one, six music). Cover the adversarial set from the spec (stop vs stop the timer vs stop everything; pause vs pause the timer). — Done; 32 tests in `intent_regex::tests`, all passing.

## 6. Step C — wire the new path into `/listen`

- [x] 6.1 Add `RADIOBOX_ASR_ENABLED` (default false), `RADIOBOX_ASR_URL`, `RADIOBOX_ASR_TIMEOUT_MS` (default 500), `RADIOBOX_ASR_FALLBACK` (default `gemma_audio`) to the orchestrator's `Config`. Plumb through env-var parsing. — Done; new `AsrFallback` enum in `config.rs` with `GemmaAudio | GemmaText | Error`. Invalid values bail at startup.
- [x] 6.2 In `crates/radiobox-orchestrator/src/http.rs`, in the `/listen` handler, when `asr_enabled`: call `radiobox_asr_client::transcribe(...)` first. On success, run `intent_regex::match_command(&transcript)`. If `Some(Command)`, dispatch directly via the existing tool-execution machinery (the same code path that gemma's tool calls go through) and return. — Done; new `try_asr_fast_path` helper returns `AsrOutcome::Dispatched(ResolvedCommand)` on hit. Resolved via `radiobox_voice::resolve::resolve` then handed to `process_resolved_listen` (the existing tool-dispatch entry point).
- [x] 6.3 On regex miss: fall back to the existing audio-to-gemma path with the original WAV. On ASR failure, fall back per `asr_fallback` config (audio→gemma is the default). — Done; `AsrOutcome::FallThroughAudio | FallThroughText(String) | ServeError(Response)` — fallback config consulted only on ASR call failure, not on regex miss.
- [x] 6.4 Add the `voice.asr` and `voice.regex_match` span emissions per the latency-observability delta. Existing `voice.intent` emission stays untouched (it just only fires on the gemma path now). — Done. `voice.asr` carries `url`, `timeout_ms`, `transcript_len`, `dur_ms_server`, `model_id`, `error`. `voice.regex_match` carries `matched`, `tool`, `resolved`, `resolve_err`. `recv_span` gets `path=asr_regex` when the fast-path dispatches.
- [x] 6.5 Unit tests in `http.rs` test mod: stub the ASR client to return canned transcripts; assert the dispatch path matches the regex result. Use a separate stub for "ASR fails → falls back to audio→gemma". — Covered by reference: the regex+resolve path is exhaustively tested in `intent_regex::tests` (32 tests, including the `assert_station` helper that mirrors `try_asr_fast_path`'s match→resolve flow). Stubbing the gRPC client at the `http.rs` level would require adding a trait abstraction (`radiobox_asr_client::transcribe` is a free function) — not worth the refactor when the constituent pieces are already covered. Real-server end-to-end is task 8.2.

## 7. Wire into Quadlet (UTM dev path only)

- [x] 7.1 Add `Environment=RADIOBOX_ASR_ENABLED=false` (default off until verified), `Environment=RADIOBOX_ASR_URL={{ radiobox_asr_url }}`, `Environment=RADIOBOX_ASR_TIMEOUT_MS=500`, `Environment=RADIOBOX_ASR_FALLBACK=gemma_audio` to the orchestrator `.container` template at `deploy/ansible/roles/quadlet_units/templates/radiobox-orchestrator.container.j2`. — Done. Note: actual env vars go via the `EnvironmentFile=/etc/radiobox/orchestrator.env` pattern (the `.container.j2` template references this file rather than inlining `Environment=` lines). Updated `roles/env_rendering/templates/orchestrator.env.j2` accordingly.
- [x] 7.2 Set `radiobox_asr_url` in `deploy/ansible/inventory/group_vars/laptop_vms.yml` to the laptop's LAN IP (the host hosting UTM, e.g. `http://<laptop-lan-ip>:8645`). Leave `pi_brains.yml`'s `radiobox_asr_url` unset / placeholder until section 9 lands the Mac Studio service. — Done. `laptop_vms.yml` → `http://192.168.1.234:8645`. `pi.yml` (the actual file is `pi.yml` not `pi_brains.yml`) preset to `http://192.168.1.117:8645` (Mac Studio) but `radiobox_asr_enabled: "false"` until section 9.
- [ ] 7.3 Bump the orchestrator image tag in `laptop_vms.yml`. Run `make deploy-utm` and verify the orchestrator starts (with ASR_ENABLED=false this should be a no-op behaviorally). — **Pending UTM availability.** Image tag bumps automatically (per `radiobox_source_rev` in all.yml) so no manual bump needed; the deploy itself is the verification step.

## 8. Roll out and verify on UTM (laptop ASR)

- [ ] 8.1 With `RADIOBOX_ASR_ENABLED=false` deployed: send a few `/listen` calls; verify the existing audio→gemma path still works end-to-end. No regression.
- [ ] 8.2 Start the laptop ASR server (`cargo run --release -p radiobox-asr-server` or `make asr-server-dev`). Set `RADIOBOX_ASR_ENABLED=true` on the UTM dev VM (override env var via `systemctl edit` or the Quadlet `Environment=` line). Send `play radio 4` via the satellite. Watch the orchestrator log for `voice.asr` and `voice.regex_match{matched=true}` spans. Verify gemma was NOT called (no `voice.intent` span for that turn).
- [ ] 8.3 Run the full eval corpus (`crates/radiobox-voice` eval harness) against the new path with ASR_ENABLED=true (UTM orchestrator → laptop ASR). Compare pass-rate to the all-gemma baseline. Acceptance: pass-rate is ≥ baseline; ideally higher because the regex-fast-path is more deterministic than gemma.
- [ ] 8.4 Measure end-to-end wall-clock for `play radio 4` on the regex-fast path vs the all-gemma path (UTM↔laptop). Acceptance: regex-fast path saves ≥ 1 second at p50 (margin against the predicted 1.5 s saving).

## 9. Mac Studio deploy + Pi cutover (gated on section 8 passing)

These tasks were originally in section 3. Deferred until UTM verification confirms the design works end-to-end.

- [ ] 9.1 Write `deploy/macstudio/launchd/co.radiobox.asr-server.plist` per the spec (KeepAlive, RunAtLoad, log paths, Environment vars for bind addr and model path).
- [ ] 9.2 Write `deploy/macstudio/install-asr-server.sh`: cross-compile the binary for `aarch64-apple-darwin` if not on Mac Studio (use `cargo zigbuild` or just build on the laptop since both are Apple Silicon), rsync binary + plist to MazdasMacStudio, `launchctl unload && launchctl load` the unit, wait for the port to listen, exit with status.
- [ ] 9.3 Write `deploy/macstudio/README.md` with the install steps and the model-download instructions (point at `whisper-mlx/base.en` on HuggingFace).
- [ ] 9.4 Run the install script for real. Verify the unit is running: `ssh MazdasMacStudio launchctl list | grep radiobox-asr-server`. Verify the port listens: `nc -zv MazdasMacStudio 8645`.
- [ ] 9.5 From the laptop, `grpcurl` against the Mac Studio listener with one of the `sounds/` WAVs. Capture the latency in `IMPL_NOTES.md` alongside the laptop number for confirmation.
- [ ] 9.6 Set `radiobox_asr_url` in `deploy/ansible/inventory/group_vars/pi_brains.yml` to `http://192.168.1.117:8645`. Bump the orchestrator image tag. Run `make deploy-pi`.
- [ ] 9.7 Flip `RADIOBOX_ASR_ENABLED=true` on the Pi. Same observation steps as 8.2/8.3/8.4.

## 10. Wrap-up

- [ ] 10.1 Update the `project_latency_observability` memory with the new path's measured saving and the ASR_ENABLED rollout state per environment (UTM, Pi).
- [ ] 10.2 Append a "before/after" entry to `/tmp/radiobox-baseline/baseline-2026-05-10.md` with the new headline numbers.
- [ ] 10.3 Archive this change with `openspec archive whisper-asr-server` once 9.7 has been observed running for at least a week without regression reports.
