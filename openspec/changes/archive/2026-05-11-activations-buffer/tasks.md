## 1. Module: `activations.rs` (orchestrator-local)

- [x] 1.1 Create `crates/radiobox-orchestrator/src/activations.rs`. Add `pub mod activations;` to `lib.rs`.
- [x] 1.2 Define `ActivationEvent` struct: `turn_id: Uuid`, `recorded_at: DateTime<Utc>`, `wav: Vec<u8>`, `asr: Option<AsrInfo>`, `intent: IntentInfo`, `outcome: OutcomeInfo`, `total_ms: u64`. Inner structs match the spec's JSON shape one-to-one. Derive `Serialize` for the JSON-serialised parts.
- [x] 1.3 Define `ActivationConfig { enabled: bool, dir: PathBuf, cap: usize, max_wav_bytes: usize }`. Construct from the orchestrator `Config` in 4.1.
- [x] 1.4 Define `ActivationWriter` holding the config and an `Arc<Mutex<()>>` to serialise the write+evict critical section (so two concurrent records can't race the FIFO count).
- [x] 1.5 Implement `ActivationWriter::record(&self, event: ActivationEvent)`. When `!enabled`: return immediately. When `event.wav.len() > max_wav_bytes`: increment a `dropped_oversized` counter, log at `info!` once per N drops, and return without writing. Otherwise spawn a tokio task that calls `write_one` and logs any error at `warn!` (never propagates back to the caller).
- [x] 1.6 Implement `write_one`: filename stem = `event.recorded_at.format("%Y-%m-%dT%H-%M-%S-%3fZ")` + `_` + first 8 chars of `turn_id`. Write `<stem>.wav` and `<stem>.json` atomically (write to `.tmp` then rename). Then evict.
- [x] 1.7 Implement `evict`: list directory, group files by stem, sort stems descending (newest first), keep the first `cap` stems, delete every file belonging to older stems. Holds the `Mutex` from 1.4 across list+delete.
- [x] 1.8 Unit test: `record_writes_pair` — record one event with stub bytes; assert both `.wav` and `.json` files appear in a tempdir.
- [x] 1.9 Unit test: `evict_caps_at_n` — record `cap + 5` events; assert exactly `cap` stems remain and they are the newest 5.
- [x] 1.10 Unit test: `oversized_wav_dropped` — record an event whose `wav.len()` exceeds `max_wav_bytes`; assert no files were written.
- [x] 1.11 Unit test: `disabled_is_noop` — `enabled = false`; assert `record` writes nothing even when called many times.

## 2. Thread the ASR transcript out of `try_asr_fast_path`

- [x] 2.1 In `crates/radiobox-orchestrator/src/http.rs` extend `AsrOutcome::Dispatched` to carry `transcript: String`, `asr_dur_ms_server: u32`, `asr_model_id: String` alongside the `ResolvedCommand`. Same fields added to a new struct `AsrInfo` returned alongside other variants where applicable (only `Dispatched` and `FallThroughText` actually have ASR data; `FallThroughAudio` may carry `Option<AsrInfo>` for the regex-miss-after-successful-ASR case).
- [x] 2.2 Update `try_asr_fast_path` to populate the new fields from the existing `transcribe` response (the data is already on hand; today it's logged then dropped).
- [x] 2.3 Update the three `match` arms in `post_listen` to capture the new fields into local variables for use by the activation event built at the end of the request.

## 3. Wire the writer into `/listen`

- [x] 3.1 Construct one `ActivationWriter` at orchestrator startup (in `ServerState`) from the parsed `Config`. Wrap in `Arc` so handler clones are cheap.
- [x] 3.2 At the end of `post_listen`, on every exit path (asr-regex success, gemma success, gemma failure, ASR failure, validation failure), build an `ActivationEvent` with: turn_id, now() in UTC, the original `bytes` from multipart, `asr` populated when ASR ran, `intent` populated with skill placeholder `"monolithic"`, `via` (`"regex"` for asr-regex success, `"llm"` for the gemma path, `"none"` when no intent was produced), `command`/`args` from the resolved tool call when present, `outcome` (`"success" | "error" | "refused"`), `total_ms` measured from request start. Call `state.activation_writer.record(event)`.
- [x] 3.3 Make sure the recording happens AFTER the response is built but BEFORE the function returns — fire-and-forget so it can't add latency. Existing latency spans must not include any activation work.
- [x] 3.4 Integration test in `http.rs` test mod: drive `/listen` against an in-memory writer pointed at a tempdir; assert one stem appears with both files; assert the JSON contains the expected `intent.command` and `outcome="success"`.

## 4. Config and env wiring

- [x] 4.1 Extend `crates/radiobox-orchestrator/src/config.rs` with the four `ActivationConfig` fields. Defaults match the spec (`enabled=true`, `dir=/var/lib/radiobox/activations`, `cap=100`, `max_wav_bytes=400_000`). Invalid values bail at startup with a clear error.
- [x] 4.2 Update `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` to render the four new env vars from inventory variables (`radiobox_activations_enabled`, `radiobox_activations_dir`, `radiobox_activations_cap`, `radiobox_activations_max_wav_bytes`) with the defaults above.
- [x] 4.3 Add the four inventory defaults to `deploy/ansible/inventory/group_vars/all.yml` (or wherever the other `radiobox_*` defaults live) so unset = off, not undefined-jinja.

## 5. Quadlet volume + container mount

- [x] 5.1 Add a new `radiobox-activations.volume` Quadlet template under `deploy/ansible/roles/quadlet_install/templates/` mirroring the shape of any existing `.volume` units in that role. If no `.volume` units exist yet, define the unit as: `[Volume]` + `VolumeName=radiobox-activations` (no further options needed for a default named volume).
- [x] 5.2 Update `deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2` — add `Volume=radiobox-activations.volume:/var/lib/radiobox/activations:Z` so the volume mounts at the path the orchestrator writes to. The `:Z` SELinux relabel matches the convention used elsewhere if present; drop it if other volumes in this stack don't use it (Pi/UTM are not SELinux-enforcing — confirm during deploy). _(Dropped `:Z` to match the existing `radiobox-whatsapp-data.volume` mount convention; Pi/UTM aren't SELinux-enforcing.)_
- [x] 5.3 Make sure the Quadlet install role's file list / templates loop includes the new `.volume` unit.
- [x] 5.4 Add `~/radiobox/activations/` (and `radiobox-activations/`) to `.gitignore` for the laptop bare-cargo dev path.

## 6. Verify on UTM

- [ ] 6.1 `make deploy-utm` with defaults (capture enabled). Confirm the orchestrator starts, the named volume exists (`podman volume ls | grep radiobox-activations`), and the path mounts inside the container (`podman exec radiobox-orchestrator ls -ld /var/lib/radiobox/activations`).
- [ ] 6.2 Send 5 distinct `/listen` calls (mix of regex-fast-path and gemma-fallback, mix of success and error outcomes). SSH into UTM and `podman exec radiobox-orchestrator ls -la /var/lib/radiobox/activations` — expect 5 stems, 10 files, all readable JSON.
- [ ] 6.3 Read one `.json` and confirm it contains a populated `asr` block for an ASR-fast-path turn and a `null` `asr` block for an ASR-disabled turn (toggle `RADIOBOX_ASR_ENABLED` mid-test).
- [ ] 6.4 Set `radiobox_activations_enabled: "false"` for UTM, redeploy, send one `/listen`, confirm no new files appear. Flip back to `"true"` for the remaining tasks. Verifies the opt-out path works.
- [ ] 6.5 Drive 105 `/listen` calls (script: loop over `sounds/manifest.toml`); confirm that exactly 100 stems remain afterwards. Verifies FIFO eviction.
- [ ] 6.6 Drive one `/listen` with a synthetic 30 s WAV (longer than 12.5 s). Confirm no file was written and the `dropped_oversized` log line appeared.
- [ ] 6.7 Run the existing eval corpus (`scripts/eval-orchestrator.py` from the whisper-asr-server change) end-to-end with activations enabled; confirm no regression in pass rate vs. the last recorded baseline (whisper-asr-server task 8.3 = 45/49). The activation writer must not change voice intent results.

## 7. Spec validation

- [x] 7.1 `openspec validate activations-buffer` passes.
- [ ] 7.2 `openspec diff activations-buffer` shows only the additions described in the proposal. _(N/A in this CLI version — `diff` subcommand was removed; use `openspec show activations-buffer` for the full delta.)_
