## 0. Phase 0 — Validate Moonshine Medium MLX

The whole change gates here. Run before any architectural work. All other phases assume the gate passes.

- [ ] 0.1 Pick a Mac with Apple Silicon and write `scripts/spike-moonshine-medium.py` that loads `mlx-community/moonshine-medium-streaming-fp16`, walks every entry in [`sounds/manifest.toml`](../../../sounds/manifest.toml), and writes per-utterance `{file, expected_transcript, heard_text, elapsed_ms_warm, wer}` plus aggregates to `openspec/changes/voice-tiered-asr/results/medium-<host>-<date>.json`.
- [ ] 0.2 Document the install command + model download path + license verdict at the top of the script and in `report.md`.
- [ ] 0.3 Run on a warm model (1 warm-up call, then `--runs 3` per WAV; report median over the warm runs). Capture results.
- [ ] 0.4 Compute closed-set WER (live-radio + playback-control entries only; programme `play_audio` entries excluded from the WER calc but kept in the per-utterance log). Gate: ≤5%.
- [ ] 0.5 Verify the Tiny-killers transcribe non-empty: `Resume`, `Quieter`, `1Xtra` (file: `play-1xtra.wav`). Mark each pass/fail explicitly in the report.
- [ ] 0.6 Capture per-utterance warm latency. Gate: p50 ≤200 ms for ≤4-second WAVs.
- [ ] 0.7 Write `openspec/changes/voice-tiered-asr/report.md`. One page max. Sections: setup; closed-set WER; Tiny-killer verdicts; latency p50/p95; license check; recommendation (proceed / adjust / abandon). Reference earlier `pi-asr-spike` recommendation tone.

If any of 0.4 / 0.5 / 0.6 fails, stop. Update the recommendation and revisit.

## 1. Phase 1 — Rule matcher (offline, no ASR yet)

- [ ] 1.1 Add `crates/radiobox-voice/src/rule.rs`. Public surface: `pub fn match_command(transcript: &str) -> Option<Command>`. Internally: lowercase + strip punctuation + collapse whitespace + apply existing word-digit normaliser from [`resolve.rs`](../../../crates/radiobox-voice/src/resolve.rs) + try the five pattern families (live radio with `resolve_station()`, playback control, now-playing, search, permissive `play X` → `play_audio`).
- [ ] 1.2 Wire `Command` so the rule matcher emits the same `ResolvedCommand` shape `intent()` produces today (with `heard_text = transcript`). Reuse [`tools.rs`](../../../crates/radiobox-voice/src/tools.rs) types; do not redefine.
- [ ] 1.3 Add `crates/radiobox-voice/tests/rule_corpus.rs` that loads `sounds/manifest.toml` and asserts: rule-match rate ≥85% on the closed-set entries; 0 false-positive on refusal entries (`whats-the-weather-tomorrow.wav` and similar — match against the manifest's `expect_unresolved` flag).
- [ ] 1.4 Document the grammar in `crates/radiobox-voice/src/rule.rs` doc comment with examples for each pattern family. Note explicit non-coverage (e.g. `1Xtra` if Phase 0 says it still mis-transcribes — route to fallback).

## 2. Phase 2 — Wire ASR + rule into `intent()`; orchestrator goes Mac-native

### 2.A — `radiobox-asr` crate (mlx-rs, in-process)

- [ ] 2.A.1 Add `crates/radiobox-asr/Cargo.toml`. Deps: `mlx-rs`, `mlx-nn`, `tokio`, `tracing`, `thiserror`, `serde`. Add to workspace `Cargo.toml` members.
- [ ] 2.A.2 Define `Asr` trait + `Transcript { text: String, model: String, elapsed_ms: u32 }` in `crates/radiobox-asr/src/lib.rs`.
- [ ] 2.A.3 Port Moonshine model to `crates/radiobox-asr/src/moonshine/{mod,encoder,decoder,tokenizer}.rs`. Mirror the upstream Python `moonshine` package's module structure 1:1; no architectural rewrites. Load `safetensors` weights (or whatever the MLX format ships) from a local cache path.
- [ ] 2.A.4 `MoonshineMlx::new(model_path: PathBuf)` loads weights once; `transcribe(&self, wav: &[u8])` returns a `Transcript`. WAV decode via the existing `hound` dependency or add a minimal one.
- [ ] 2.A.5 Add `crates/radiobox-asr/tests/corpus.rs` that runs the in-process backend against `sounds/manifest.toml`. Asserts WER ≤ Phase 0 result + 0.5pp slack and p50 latency ≤ Phase 0 result + 20% slack.
- [ ] 2.A.6 **If 2.A.3 stalls for >1 day**: cut over to the sidecar fallback (section 2.B). Note the call in `report.md`.

### 2.B — Sidecar fallback (only if 2.A.6 triggers)

- [ ] 2.B.1 Create `asr-sidecar/` with `pyproject.toml`, `src/asr_sidecar/main.py` (FastAPI: `POST /transcribe`, `GET /health`).
- [ ] 2.B.2 Add `crates/radiobox-asr/src/sidecar.rs` — `SidecarClient` impl of `Asr` over `reqwest`.
- [ ] 2.B.3 Add `deploy/mac/com.radiobox.asr.plist` launchd unit.
- [ ] 2.B.4 Backend selection in `radiobox-asr` via `RADIOBOX_ASR_BACKEND={mlx,sidecar}` env; default `mlx` on Apple Silicon, `sidecar` elsewhere.

### 2.C — Wire into the voice pipeline

- [ ] 2.C.1 `crates/radiobox-voice/Cargo.toml` — depend on `radiobox-asr`.
- [ ] 2.C.2 Modify `intent()` in [`lib.rs`](../../../crates/radiobox-voice/src/lib.rs): `Input::Audio(bytes)` → ASR (emit `voice.asr` span) → rule matcher (emit `voice.rule` span) → matched ? construct `ResolvedCommand` and return : Gemma fallback (existing `voice.intent` span; add attr `fallback_reason="rule_miss"`).
- [ ] 2.C.3 Modify [`ollama.rs`](../../../crates/radiobox-voice/src/ollama.rs): accept `Option<&str>` transcript hint. If `RADIOBOX_VOICE_FALLBACK_TEXT_ONLY=1`, drop the WAV attachment and pass the transcript as a user message; otherwise keep current shape and append the transcript as a hint line.
- [ ] 2.C.4 Add env flags: `RADIOBOX_VOICE_DISABLE_RULES`, `RADIOBOX_VOICE_FORCE_FALLBACK`, `RADIOBOX_VOICE_FALLBACK_TEXT_ONLY`. Default off; document in [`config.rs`](../../../crates/radiobox-orchestrator/src/config.rs).
- [ ] 2.C.5 Extend [`eval.rs`](../../../crates/radiobox-voice/src/eval.rs) to record per-result `path: rule|gemma` and per-stage `elapsed_ms`. Update the eval reporter to split pass-rate and latency by path.

### 2.D — Latency observability deltas

- [ ] 2.D.1 Update [`openspec/specs/latency-observability/spec.md`](../../../openspec/specs/latency-observability/spec.md): add `voice.asr` and `voice.rule` to the orchestrator stage list. Soften `voice.intent` requirement to "emitted on rule miss only". Add headline metric split.
- [ ] 2.D.2 Update [`scripts/latency-waterfall.py`](../../../scripts/latency-waterfall.py) to render the two new spans and split the `wake → first audio byte` headline by path.

### 2.E — Mac-native deployment

- [ ] 2.E.1 Add `deploy/mac/com.radiobox.orchestrator.plist` (launchd) + `deploy/mac/install.sh` (or equivalent in the existing harness).
- [ ] 2.E.2 Update [`crates/radiobox-orchestrator/src/config.rs`](../../../crates/radiobox-orchestrator/src/config.rs) defaults: resolver URL → `http://<pi>.local:3000`; Ollama URL → `http://127.0.0.1:11434`.
- [ ] 2.E.3 Update [`satellite/`](../../../satellite/) config to point `/listen` at the Mac's hostname.
- [ ] 2.E.4 Add a `make test-mac-orchestrator` smoke target that boots the binary natively and hits `/health`.

## 3. Phase 3 — Production hardening + cutover

- [ ] 3.1 Remove `radiobox-orchestrator.service` from the Pi group in [`deploy/ansible/inventory/hosts.yml`](../../../deploy/ansible/inventory/hosts.yml). Keep [`radiobox-orchestrator.container.j2`](../../../deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2) for the lima/UTM dev mirror only.
- [ ] 3.2 Flip `RADIOBOX_VOICE_FALLBACK_TEXT_ONLY` default to on. Re-run the eval corpus and confirm no regression.
- [ ] 3.3 Run `make test-from-scratch-deployment` for the Pi side; run the new launchd-install dry-run for the Mac side.
- [ ] 3.4 24-hour soak with real-mic usage; verify rule-path p50 ≤300 ms holds.
- [ ] 3.5 Update [`DESIGN.md`](../../../DESIGN.md) topology section: orchestrator on Mac, Pi as thin satellite + playback host.
- [ ] 3.6 Archive this change.
