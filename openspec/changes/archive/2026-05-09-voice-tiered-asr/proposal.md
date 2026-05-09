## Why

Wake-to-audio latency is currently ~2.5s warm on the Mac Studio, dominated by `voice.intent` — Gemma 4 E4B-it via Ollama doing speech-to-tool-call in one multimodal forward pass. Most utterances are drawn from a small closed set (10 BBC live stations, ~6 playback verbs, "what's playing") that doesn't need an LLM at all. A deterministic rule layer over a transcript would route those in microseconds; only ambiguous or out-of-grammar utterances need to reach the LLM.

This change introduces a tiered pipeline:

1. **ASR** — Moonshine Medium (MLX, `mlx-community/moonshine-medium-streaming-fp16`) running on the Mac, in-process via the [`mlx-rs`](https://github.com/oxideai/mlx-rs) Rust binding. Produces a transcript.
2. **Rule matcher** — pure-text grammar over the transcript covering live radio (with station-name resolution), playback control, "what's playing", search, and a permissive `play X` → `play_audio` fallback. Emits a `Command` directly when matched.
3. **Gemma fallback** — when no rule matches, the existing Ollama path runs, but text-only (transcript hint, no WAV attachment) for ~30–40% lower fallback latency.

To make MLX viable, the orchestrator moves from a Pi quadlet to a native Mac process so MLX (Apple-Silicon-only) and Ollama (already host-native) share loopback. Pi keeps the resolver (UK-IP via Gluetun netns), mpv, piper TTS, wakeword, and the speaker — it becomes a thin satellite plus playback host.

The prior [pi-asr-spike](../archive/2026-05-07-pi-asr-spike/) showed Moonshine **Tiny** ONNX failed accuracy (WER 21.4%, gate ≤5%) with silent dropouts on single-word verbs (`Resume`, `Quieter`). Moonshine **Medium** has not been measured. Phase 0 of this change retires that risk before any architectural work.

Targets: rule-path total p50 ≤300 ms; Gemma-fallback no slower than today; eval-corpus pass rate ≥ today's baseline.

## What Changes

### Phase 0 — Validate Moonshine Medium MLX (this change ships only this phase initially)

- **NEW:** [`scripts/spike-moonshine-medium.py`](../../../scripts/spike-moonshine-medium.py) — disposable harness that loads `mlx-community/moonshine-medium-streaming-fp16` via the upstream `useful-moonshine-mlx` package, runs all entries in [`sounds/manifest.toml`](../../../sounds/manifest.toml), records per-utterance heard_text + WER + warm-inference latency, writes a JSON results file. Mirrors the structure of the existing `spike-voice-models.py`.
- **NEW:** `openspec/changes/voice-tiered-asr/report.md` — written at end of Phase 0 with WER + p50/p95 latency + Tiny-killer verdicts (`Resume`, `Quieter`, `1Xtra`) + recommendation (proceed / adjust / abandon).

### Phase 1 — Rule matcher (no ASR; matches against ground-truth transcripts)

- **NEW:** `crates/radiobox-voice/src/rule.rs` — pure-text intent matcher. Input: `&str` transcript. Output: `Option<Command>`. Reuses [`resolve.rs::resolve_station()`](../../../crates/radiobox-voice/src/resolve.rs) and word-digit normalisation.
- **NEW:** `crates/radiobox-voice/tests/rule_corpus.rs` — runs the matcher against `manifest.toml`'s `transcript` field offline. Asserts ≥85% closed-set match, 0 false-positive on refusal cases.
- Grammar covers: live radio (`play|put on|listen to <station>`), playback control (`stop|pause|resume|next|previous|louder|quieter|turn it up|turn it down`), now-playing (`what's playing|what's on|what am I listening to`), search (`find|search for X`), permissive `play X` → `play_audio` if station resolution fails.

### Phase 2 — Wire ASR + rule into `intent()`; orchestrator goes Mac-native

- **NEW:** `crates/radiobox-asr/` workspace crate. `Asr` trait with `MoonshineMlx` (default, `cfg(target_os = "macos", target_arch = "aarch64")`) using `mlx-rs` + `mlx-nn` to run the model in-process, holding the warm graph in `ServerState`. Forward-pass code (`encoder`, `decoder`, `tokenizer`) ported 1:1 from the upstream Python `moonshine` package.
- **NEW (fallback only):** `asr-sidecar/` — Python FastAPI service, `POST /transcribe` over loopback. Used iff the Rust forward-pass port hits a blocker. Decision point: spike the port for ≤1 day; if not green by then, switch to sidecar.
- **MODIFY:** [`crates/radiobox-voice/src/lib.rs`](../../../crates/radiobox-voice/src/lib.rs) — `Input::Audio` branch becomes ASR → rule → (matched ? dispatch : Gemma fallback). New env flags: `RADIOBOX_VOICE_DISABLE_RULES`, `RADIOBOX_VOICE_FORCE_FALLBACK`, `RADIOBOX_VOICE_FALLBACK_TEXT_ONLY` (default off in Phase 2).
- **MODIFY:** [`crates/radiobox-voice/src/ollama.rs`](../../../crates/radiobox-voice/src/ollama.rs) — accept optional transcript hint; honour `FALLBACK_TEXT_ONLY`.
- **MODIFY:** [`crates/radiobox-voice/src/eval.rs`](../../../crates/radiobox-voice/src/eval.rs) — record per-result `path: rule|gemma` and per-stage timings.
- **NEW (deploy):** `deploy/mac/com.radiobox.orchestrator.plist` — launchd unit running the orchestrator binary natively next to Ollama.
- **MODIFY:** [`deploy/ansible/inventory/hosts.yml`](../../../deploy/ansible/inventory/hosts.yml) — orchestrator removed from the Pi inventory; remains on lima/UTM dev mirror only (sidecar fallback for non-Apple-Silicon contributors).
- **MODIFY:** Satellite `/listen` URL flips from `127.0.0.1` to `<mac>.local`. Orchestrator's resolver client URL flips from `127.0.0.1:3000` to `<pi>.local:3000`.

### Phase 3 — Production hardening + cutover

- Pi quadlet for `radiobox-orchestrator` removed (template kept for dev mirror only).
- `RADIOBOX_VOICE_FALLBACK_TEXT_ONLY` flips to default-on once corpus data confirms ASR reliability.
- 24-hour soak; rule-path p50 ≤300 ms held.
- Streaming ASR (satellite WebSocket → sidecar `/transcribe/stream`) tracked as a follow-up change, not in scope here.

## Capabilities

### Modified: `speech-understanding`

- New requirement: audio inputs run an ASR stage prior to intent recognition; `heard_text` derives from the ASR transcript, not the LLM.
- New requirement: a deterministic rule layer routes closed-set utterances directly to a `Command`, bypassing the LLM. The five tool-name contract (`play_live_radio`, `play_audio`, `playback_control`, `search_bbc_sounds`, `now_playing`) is unchanged.
- Existing 1500 ms warm-path budget tightens: text-input p50 ≤300 ms when rule-matched; ≤1500 ms on Gemma fallback (text-only) holds.

### Modified: `latency-observability`

- New spans: `voice.asr` (always emitted on audio input; attrs: `model`, `backend`, `transcript_len`, `elapsed_ms`), `voice.rule` (always emitted; attrs: `matched`, `tool`).
- Existing `voice.intent` span semantics relax to "emitted on rule miss only"; new attr `fallback_reason="rule_miss"`.
- Headline derived metric `wake → first audio byte` splits by path (rule vs fallback).

### Modified: `orchestrator-packaging`

- New deployment target: macOS native via launchd. Pi quadlet path deprecated for the orchestrator; retained for dev mirror.

## Impact

- **Code:** New `radiobox-asr` crate; rule matcher + tests in `radiobox-voice`; small refactor to `intent()`; orchestrator config defaults updated; satellite config updated (`/listen` URL).
- **Models / data:** Adds `mlx-community/moonshine-medium-streaming-fp16` weights as a runtime dependency (cached locally; not fetched at runtime in production). License check is a Phase 0 task.
- **APIs / external surface:** No change to MCP tool surface, `/listen` multipart shape, or resolver `/play` contract. New env flags listed above.
- **Tests / fixtures:** Reuses `sounds/manifest.toml` corpus. New rule-matcher unit tests; new corpus pass-rate eval; new latency budgets in the eval harness.
- **Deployment:** New launchd unit on the Mac. Pi inventory removes orchestrator quadlet (Phase 3). `make test-from-scratch-deployment` extended with a launchd-install dry-run.
- **Risk:** mlx-rs forward-pass port effort is the primary unknown. Sidecar fallback is the documented escape hatch. Phase 0 retires the Moonshine-Medium-accuracy risk before any of that work begins.
