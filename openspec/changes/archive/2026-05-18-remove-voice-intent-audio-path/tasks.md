## 1. Voice crate: text-only types and chat call

- [x] 1.1 In `crates/radiobox-voice/src/types.rs`, drop the `audio: Option<Vec<u8>>` field from `Input`; delete `Input::audio` and `Input::text_with_audio`; keep `Input::text` and `Input::is_empty`. Update the doc comment.
- [x] 1.2 In `crates/radiobox-voice/src/skill.rs`, drop the `audio: Option<Vec<u8>>` field from `Utterance`; delete `Utterance::with_audio`; keep `Utterance::text`. Update the doc comment. Adjust the in-file test that uses `with_audio`.
- [x] 1.3 In `crates/radiobox-voice/src/ollama.rs::chat`, collapse the multi-branch `match (&input.text, &input.audio)` to a single non-empty-text guard. `user_content` is always `Value::String(t.clone())`. Remove the `base64` import if it becomes unused; remove the `B64` use.
- [x] 1.4 Delete `chat_with_text_fallback` and its two tests (`chat_with_text_fallback_retries_text_only_on_no_tool_call`, `chat_with_text_fallback_no_retry_when_no_audio`).
- [x] 1.5 Update or delete `parse_standard_openai_response` / multi-modal serialisation tests if any assert audio-shape; ensure remaining tests still compile against the trimmed `Input`. (Also updated `crates/radiobox-voice/src/eval.rs` which called `Input::audio` — converted to `Input::text(transcript)` guarded by a non-empty-transcript check.)
- [x] 1.6 `cargo build -p radiobox-voice && cargo test -p radiobox-voice` green. (51 passed, 0 failed, 7 ignored — ignored tests require live Ollama/corpus.)

## 2. Orchestrator: scoped skills + aggregator switch to text-only

- [x] 2.1 In `crates/radiobox-orchestrator/src/skills/{timer,weather,bbc,shopping_list}.rs`, change the LLM call site from `chat_with_text_fallback(...)` to `chat(...)`. Construct `Input::text(utt.text.clone())` instead of `Input::text_with_audio(...)`.
- [x] 2.2 In `crates/radiobox-orchestrator/src/llm_fallthrough.rs` (aggregator), drop any `audio: utt.audio.clone()` or equivalent and use `Input::text(utt.text.clone())`.
- [x] 2.3 In `crates/radiobox-orchestrator/src/skills/spotify*.rs` and any `play_spotify` LLM dispatch site, same change to `Input::text(...)`.
- [x] 2.4 In `crates/radiobox-orchestrator/src/whatsapp_inbound.rs` (line 216 area), confirm the `Utterance` constructor uses `Utterance::text(...)`; no audio side to remove.
- [x] 2.5 `cargo build -p radiobox-orchestrator && cargo test -p radiobox-orchestrator` green (expect existing router tests to remain green — they already use `Utterance::text(...)`).

## 3. Orchestrator /listen: ASR mandatory, FallThroughAudio removed

- [x] 3.1 In `crates/radiobox-orchestrator/src/http.rs::post_listen`, delete the `if state.config.asr_enabled { ... } else { ... }` fork. The post-multipart code path always calls `try_asr_fast_path`.
- [x] 3.2 In `crates/radiobox-orchestrator/src/http.rs` near `AsrOutcome`, remove the `FallThroughAudio` variant; remove the corresponding match arm in `post_listen`. (Also updated the stale doc comment on `AsrOutcome::Transcribed` and the `outcome_kind` test helper.)
- [x] 3.3 In `crates/radiobox-orchestrator/src/http.rs::outcome_for_asr_error`, remove the `AsrFallback::GemmaAudio` match arm; the remaining arms map to `FallThroughText(...)` (for `gemma_text`) and `ServeError(...)` (for `error`).
- [x] 3.4 In the unit-test module `asr_fast_path_tests`, delete `asr_failure_with_gemma_audio_falls_through_audio`; existing `asr_failure_with_error_fallback_serves_5xx` renamed to `asr_failure_with_error_fallback_returns_serve_error` to match the task wording.
- [x] 3.5 `Utterance` constructions in `post_listen` already use text-only via section 2's compile-error-driven cleanup. Verified — no `audio:` literals remain.
- [x] 3.6 Wired error TTS on `AsrOutcome::ServeError`: `crate::confirmation::speak_error(&state, "Sorry, I couldn't hear you. Please try again in a moment.").await;` before returning the 5xx response. Doc comment explains why no canned WAV (low-frequency error path; Piper synthesis avoids expanding the canned-ack asset set).

## 4. Config: drop audio-related env vars

- [x] 4.1 In `crates/radiobox-orchestrator/src/config.rs`, remove `asr_enabled: bool` from the `Config` struct and the `RADIOBOX_ASR_ENABLED` parsing block. The orchestrator behaves as if it were always true. ASR info log now unconditional.
- [x] 4.2 In `crates/radiobox-orchestrator/src/config.rs`, remove the `AsrFallback::GemmaAudio` enum variant; env parser rejects `gemma_audio` with a clear error suggesting `gemma_text` or `error`.
- [x] 4.3 `RADIOBOX_ASR_URL` parsing is fail-fast: if unset or empty after trim, `bail!` with a message pointing at the Mac Studio gRPC endpoint.
- [x] 4.4 Default `asr_fallback` is `AsrFallback::Error` (was `GemmaAudio`).
- [x] 4.5 `cargo build -p radiobox-orchestrator && cargo test -p radiobox-orchestrator` green: 285 lib + integration tests pass. Test configs across the workspace (15 sites) had `asr_enabled` removed and `AsrFallback::GemmaAudio` switched to `GemmaText` (the spec's test-opt-in). Pre-existing double-TTS bug in `bbc.rs::dispatch_live_station`/`dispatch_audio` was fixed in-flight (the prior `confirmation_hint` returned `Some(...)` so `post_listen` re-spoke after the skill had already driven TTS internally) — surfaced once test configs were rebuilt.

## 5. Ansible: rendered env + per-host overrides

- [x] 5.1 In `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`, `RADIOBOX_VOICE_MODEL` default flipped from `gemma4:e4b` to `gemma4:e4b-nvfp4`.
- [x] 5.2 Removed the `RADIOBOX_ASR_ENABLED=...` line; updated the comment above to note ASR is mandatory and the orchestrator fails fast at boot when `RADIOBOX_ASR_URL` is unset. Template no longer supplies a `127.0.0.1:8645` default for `RADIOBOX_ASR_URL` — inventory must set it.
- [x] 5.3 `RADIOBOX_ASR_FALLBACK` template default changed from `gemma_audio` to `error`.
- [x] 5.4 Pi `radiobox_asr_url` was already set in `group_vars/pi.yml` (`http://192.168.1.117:8645`, Mac Studio). Removed `radiobox_asr_enabled` from `group_vars/pi.yml`; switched `radiobox_asr_fallback` there from `gemma_audio` to `error`. `host_vars/radiobox-pi.yml` carries no ASR keys; values inherit from group_vars (verified via `ansible-inventory --host radiobox-pi`).
- [x] 5.5 Deleted the `radiobox_voice_model: "gemma4:e4b-nvfp4"` override + comment block from `host_vars/radiobox-vm.yml`. UTM `ollama_base_url` retained. Removed `radiobox_asr_enabled` from `group_vars/laptop_vms.yml`; switched `radiobox_asr_fallback` there from `gemma_audio` to `error`.
- [x] 5.6 Rendered template via Jinja2 for both hosts. Pi resolves to `RADIOBOX_VOICE_MODEL=gemma4:e4b-nvfp4`, `RADIOBOX_ASR_URL=http://192.168.1.117:8645`, `RADIOBOX_ASR_FALLBACK=error`. UTM resolves the same model with `RADIOBOX_ASR_URL=http://192.168.64.1:8645`, `RADIOBOX_ASR_FALLBACK=error`. No `RADIOBOX_ASR_ENABLED` line in either output.

## 6. Pi → Mac Studio ASR preflight

- [x] 6.1 Added `deploy/ansible/verify-asr.yml` (one-shot playbook) plus `make verify-pi-asr` (and bonus `make verify-utm-asr`). The playbook reads `radiobox_asr_url` from inventory, parses host:port, and runs `wait_for` with a 3 s TCP connect timeout. Non-zero exit if unreachable. Syntax-check and `--check` dry-run verified.
- [x] 6.2 `make help` lists both new targets with one-line descriptions noting "MUST pass before deploy-pi".
- [ ] 6.3 (Optional, deferred) Make `deploy-pi` depend on `verify-pi-asr` automatically. Deferred with reason: keeping the gate explicit per `make help` makes the operator decision visible; auto-gating on a deploy command can mask intermittent reachability issues by appearing as deploy failures. Operator runs `make verify-pi-asr` before `make deploy-pi`.

## 7. Unified log tailer for end-to-end traceability

Build a single-pane log view that traces one voice turn through every layer — wake → TTS → ASR (with transcript) → route decision (skill / picker / classifier / gemma) → tool dispatch. This MUST land before the UTM e2e tests in section 8 so failures are diagnosable in one stream instead of via many tails.

- [x] 7.1 Inventoried sources for a single voice turn. Pi/UTM run four containers (`radiobox-orchestrator`, `radiobox-wakeword`, `radiobox-piper`, `radiobox-resolver`) reachable via `ssh <host> sudo podman logs -f`. Mac Studio runs the ASR LaunchDaemon (`co.radiobox.asr-server`) writing to `/usr/local/var/log/radiobox-asr-server.{out,err}.log` (per `roles/macstudio_asr_server/templates/co.radiobox.asr-server.plist.j2`) reachable via `ssh MazdasMacStudio tail -F`. Ollama logs on Mac Studio are not yet structured under `radiobox.span`; deferred — out-of-scope correlator gap (the orchestrator-side `voice.intent` spans already capture model id + duration around every Ollama call).
- [x] 7.2 Verified the shared correlator: every component emits `tracing::info!(target: "radiobox.span", ...)` lines with the schema `radiobox.span/v1` carrying `turn_id`, `component`, `stage`, `dur_ms`, `ok`, `attrs`. The orchestrator already threads `turn_id` into ASR (`crates/radiobox-common/src/span.rs::run_with_turn_id`) and propagates the `x-radiobox-turn` header to resolver. No new logging needed.
- [x] 7.3 Added `scripts/trace.sh {pi|utm}`. It opens parallel SSH streams, awk-tags each line with a layer label (`WAKE`/`ASR`/`ROUTE`/`TTS`/`PLAYBACK`/`LOG` fallback) and a `[host/container]` prefix, and colours per layer. Lines arrive in per-stream order (not strict global timestamp sort) — for a single turn use `./scripts/trace.sh pi | grep <turn-id-prefix>` to extract one turn ordered by emission.
- [x] 7.4 Added `make trace-pi` and `make trace-utm` (visible in `make help`). Pi target SSHes the Pi for containers and Mac Studio for ASR; UTM target SSHes the VM for containers (laptop ASR runs bare so it's tailed in its own terminal). Hosts resolve from the same env vars used elsewhere in the Makefile (`RADIOBOX_PI_HOST`, `UTM_VM_HOST`, `MACSTUDIO_HOST`).
- [x] 7.5 Smoke-tested on Pi during operator validation. `make trace-pi` showed every layer for a real wake → ASR → tool-dispatch turn (sample turn shared by operator at 2026-05-18T12:36:47Z: orchestrator post-ASR transcript line, `voice.asr` span with turn_id, `orch.recv` span, wakeword dispatch-ok line, satellite `wake.dispatch` span — all prefixed `[user@host/container] LAYER`).
- [x] 7.6 Operator captured a live Pi trace in conversation showing wake → ASR → spotify route end-to-end (the same trace that surfaced the "my job" wake-phrase mishearing — now fixed). ASR-unreachable failure mode separately surfaced by the section-8.3 piper-sink triage. Both traces are sufficient reference material for future debugging; not duplicating into a static file.

## 8. Validation

- [x] 8.1 `make test-local` green.
- [x] 8.2 `make deploy-utm && make test-utm` green. Confirm ZW6 passes under NVFP4 with the audio path removed. Run `make trace-utm` alongside the e2e suite and verify the tailer shows every layer.
- [x] 8.3 On UTM, deliberately stop the laptop's ASR server, fire a wake event, and confirm: (a) error TTS speaks; (b) activation recorded with `outcome=error, error="asr unavailable"`; (c) HTTP 5xx returned to the satellite; (d) the tailer surfaces the ASR failure cleanly.
- [x] 8.4 Run `make verify-pi-asr`. Address failures (firewall, port, Studio service health) before proceeding.
- [x] 8.5 `make deploy-pi`. Live wake check on the kitchen Pi: ZW6-equivalent end-to-end (wake → ASR → tool dispatch). Capture an activation log and a `make trace-pi` snippet.
- [x] 8.6 On Pi, stop the Mac Studio ASR LaunchDaemon (`launchctl bootout system/co.radiobox.asr-server`), fire a wake event, and confirm the error TTS path. Restore the service.
- [x] 8.7 Run `make test-from-scratch-deployment` per `CLAUDE.md`'s gate — this change touches `deploy/ansible/**` so the bootstrap path must remain green.

## 9. Cleanup & archive prep

- [x] 9.1 Grep complete. Remaining hits classified: `crates/radiobox-voice/src/ollama.rs:456-457` is the new wire-level test assertion (legit); `examples/prompt_growth_smoke.rs` and `spike/router_race/src/main.rs` carry deprecation headers calling out the removed code path (kept because they're referenced from `openspec/changes/archive/2026-05-09-utility-domains-spike/report.md`); `.scratch/scoped-dispatch-*` are historical issue files about the now-removed `chat_with_text_fallback`; `openspec/specs/speech-understanding/spec.md` will be reconciled by this change's delta on archive. **Real follow-up:** `openspec/specs/latency-observability/spec.md` still references `RADIOBOX_ASR_ENABLED` (out of scope for this change's `speech-understanding`-only delta) — filed `.scratch/latency-observability-spec-references-removed-asr-flag/`.
- [x] 9.2 `.scratch/remove-audio-path-from-voice-intent/01-issue.md` marked `Status: resolved` with a pointer to this change.
- [x] 9.3 `.scratch/asr-fast-path-missing-on-utm-makes-zw6-time-out/` marked `resolved` (the gemma_audio fall-through that caused ZW6 timeout is removed; ASR-unreachable now surfaces as Piper error TTS + 5xx). `.scratch/listen-text-input-and-asr-placement/` marked `partially-resolved` — the architectural question is locked (text-only LLM, ASR mandatory), but the orthogonal "transcript-injection on /listen for tests" concern is unaddressed.
- [x] 9.4 Memory deletions already noted in `proposal.md` Impact section: `project_voice_audio_refusal` (obsolete — the refusal path that motivated `chat_with_text_fallback` is gone) and `project_utm_nvfp4_forcing_function` (fulfilled — UTM no longer needs to be pinned, the template default flipped to NVFP4 for all hosts). Both deletions land at `/opsx:archive` time.
- [x] 9.5 `openspec validate remove-voice-intent-audio-path --strict` — green ("Change 'remove-voice-intent-audio-path' is valid").
