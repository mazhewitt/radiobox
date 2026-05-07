## 0. Spike — gate before building (satellite, ad-hoc)

These three answers must be in before sections 1+ start. If any answer is "no", revisit the proposal.

- [ ] 0.1 **Moonshine accuracy on real input.** Capture a 50-utterance corpus through the ReSpeaker XVF3800 covering: each of the ten BBC stations (long and short forms), each playback verb, "Hey Jarvis" prefix, three regional accents, two near-miss phrases ("play radio for", "play Six Music album"). Run through Moonshine Tiny ONNX on the Pi. Record per-utterance transcript and (if exposed) confidence. Pass criterion: WER on closed-set grammar tokens ≤ 5%. Save corpus + results in `satellite/spike/` for re-runs.
- [ ] 0.2 **Moonshine confidence exposure.** Determine whether the chosen Moonshine ONNX export returns per-token log-probs or a usable utterance-level confidence. Document the answer in `satellite/spike/README.md`. This decides the Tier 2 → Tier 3 trigger shape (Decision 5 sub-case A vs B).
- [ ] 0.3 **Gemma audio + transcript behaviour.** Send a known fixture WAV to `gemma4:e4b` via Ollama with a transcript injected as either a system message or a user message; assert the model produces a valid tool call (not echoing the transcript, not refusing). Re-run the silent-refusal fixture from `project_voice_audio_refusal.md` to confirm the transcript hint suppresses refusal. Document the prompt template that works.

## 1. Shared station/verb manifest (mac-studio + satellite)

- [ ] 1.1 In `crates/radiobox-common`, audit existing station and verb tables. Add a public iterator/serialiser that yields the canonical name + alias forms per station and per verb in a stable order.
- [ ] 1.2 Add a `crates/radiobox-common/src/bin/emit_grammar_manifest.rs` binary that writes `satellite/assets/grammar-manifest.json` matching the schema in `design.md` Decision 2.
- [ ] 1.3 Run the binary, commit `satellite/assets/grammar-manifest.json` to the repo.
- [ ] 1.4 Add a `Makefile` target `make check-grammar-manifest` that re-runs the binary and `git diff --exit-code` on the manifest path; wire into CI.
- [ ] 1.5 Unit test in `radiobox-common`: round-trip the emitted JSON through serde and assert canonical IDs and at least one alias per station survive.

## 2. Satellite — VAD endpointing (satellite)

- [ ] 2.1 Add `silero-vad-onnx` (or `webrtcvad`, decided in spike 0.1) to `satellite/pyproject.toml` and bundle the ONNX asset in `satellite/assets/`.
- [ ] 2.2 In `satellite/src/wakeword.py`, replace the fixed `DEFAULT_CAPTURE_MS = 4000` window with a VAD-driven endpointing function: capture frames post-wake until 300ms of trailing silence is observed, with a 5000ms hard cap and a 200ms minimum utterance length. Preserve the existing pre-roll buffer.
- [ ] 2.3 Move the capture function into `satellite/src/capture.py` so `wakeword.py` doesn't grow unbounded; export `capture_utterance(stream, vad) -> bytes` (WAV).
- [ ] 2.4 Add `tests/test_capture_vad.py`: synthetic frame fixtures with (a) speech then 300ms silence (should endpoint), (b) speech then 100ms silence then more speech (should not endpoint), (c) speech that hits the 5000ms cap (should return capped audio with a `truncated=True` flag).
- [ ] 2.5 Update `tests/test_wakeword_dispatch.py` to use the new `capture_utterance` shape (mock VAD or use a fixture).

## 3. Satellite — Moonshine ASR (satellite)

- [ ] 3.1 Add `onnxruntime` (ARM64) to `satellite/pyproject.toml`; bundle Moonshine Tiny ONNX assets in `satellite/assets/moonshine-tiny/` (verify Apache-2.0/MIT licensing in `LICENSES.md`).
- [ ] 3.2 In `satellite/src/asr.py` (new): load Moonshine ONNX at process start, run a warming inference on a silent buffer, expose `transcribe(wav_bytes) -> { text: str, confidence: float | None }`. Confidence is `None` if spike 0.2 found the export doesn't expose it.
- [ ] 3.3 Wire ASR session lifecycle into `wakeword.py` startup: load before the wake loop begins; log the warm-up duration as a `wake.asr.warmup` span.
- [ ] 3.4 Add `wake.asr` span emission per inference: includes `text` (truncated to 200 chars in the span), `confidence` if available, and `inference_ms`.
- [ ] 3.5 Tests in `tests/test_asr.py`: golden-fixture test using a known-good WAV (recorded by user, committed under `satellite/tests/fixtures/`) — assert the transcript matches the expected string within 95% character similarity.
- [ ] 3.6 Health surface: extend the existing satellite `/health` endpoint with `{ asr: { ready, last_inference_age_ms, recent_error_rate } }`. Used by Decision 8 health-tracking and ops.

## 4. Satellite — regex grammar matcher (satellite)

- [ ] 4.1 In `satellite/src/grammar.py` (new): load `assets/grammar-manifest.json` at process start, compile per-station and per-verb regex patterns. Expose `match(transcript: str) -> Match | VerbOnly | NoMatch` per Decision 6.
- [ ] 4.2 Match rules: case-insensitive; collapse whitespace; strip leading "hey jarvis" / "jarvis" / "ok jarvis" prefix; require both a verb and (when verb requires it) an entity token; reject if any unknown content tokens remain after verb+entity stripping.
- [ ] 4.3 Tests in `tests/test_grammar.py`: parameterised across all stations (long form, short form, BBC-prefixed, with and without "hey jarvis"); each verb-only command; explicit negative tests for "play radio 4 in the kitchen" (extra tokens → NoMatch), "play kitchen cabinet" (entity not in stations table → NoMatch, falls through to slow path), "radio 4" (no verb → NoMatch).
- [ ] 4.4 Add a single `wake.regex` span per attempt: `outcome` (one of `match`/`verb_only`/`no_match`), `verb` (if any), `entity_id` (if any), `transcript_len`.

## 5. Satellite — dispatch router (satellite)

- [ ] 5.1 In `satellite/src/dispatch.py` (new): take `(wav_bytes, transcript, confidence, regex_outcome)` and return one of `Tier1Dispatch`, `Tier2ListenText`, `Tier3ListenWithTranscript`, `Tier4ListenAudioOnly`. Decision logic per Decision 5 — confidence-aware variant if available, else the no-confidence escalation path (orchestrator triggers Tier 3 by returning a typed escalation response).
- [ ] 5.2 Implement HTTP clients for `/dispatch`, `/listen/text`, and the (extended) `/listen` endpoints. All three propagate `X-Radiobox-Turn`.
- [ ] 5.3 In `wakeword.py` post-wake handler: replace the existing direct POST `/listen` with `dispatch.route(...)`. Move the existing dispatch-thread plumbing onto the new router so off-thread dispatch is preserved.
- [ ] 5.4 Implement the no-confidence-signal escalation: on a 4xx-typed `escalate_to_tier3` response from `/listen/text`, the satellite re-issues the original WAV+transcript to `/listen`. Single retry only; second failure is logged and abandoned.
- [ ] 5.5 Tests in `tests/test_dispatch.py`: each routing path with mocked HTTP, including the escalation case.
- [ ] 5.6 Update `tests/test_wakeword_dispatch.py` to assert the four-tier router behaviour against fixture inputs.

## 6. Orchestrator — `/dispatch` endpoint (vm)

- [ ] 6.1 In `crates/radiobox-orchestrator/src/http.rs`, add `POST /dispatch` accepting `{ tool: string, params: serde_json::Value, transcript: string }`. Validate the tool name against the known set (`play_live_radio`, `play_audio`, `playback_control`, etc.); typed validation error on unknown tool.
- [ ] 6.2 Wire `/dispatch` to the existing `execute_voice_play` / `execute_voice_post_action` path — the same code that today serves a tool call from Gemma's response.
- [ ] 6.3 Emit `orch.recv` and tier-specific `rank_path: "regex_fast_path"` on the resulting span. Propagate `X-Radiobox-Turn` from the request.
- [ ] 6.4 Tests in `crates/radiobox-orchestrator/tests/dispatch_endpoint.rs`: round-trip a `play_live_radio` `/dispatch` call against a mocked resolver; assert the same outgoing resolver request that `/listen` produces today for the same intent.
- [ ] 6.5 MCP contract test update — assert `/dispatch` is NOT exposed via `GET /mcp/tools` (it's an internal satellite endpoint, not part of the MCP tool surface).

## 7. Orchestrator — `/listen/text` endpoint + text-only Gemma (vm)

- [ ] 7.1 In `crates/radiobox-voice/src/lib.rs`, add a `intent_from_text(transcript: &str) -> Result<ResolvedPlayable>` that calls Gemma in text mode (no `input_audio` content part). Reuses existing tool schemas and the same response parsing.
- [ ] 7.2 Add a `keep_alive: "24h"` parameter to the text-only call to match the existing audio path's behaviour (don't reintroduce cold-start cliffs).
- [ ] 7.3 In `crates/radiobox-orchestrator/src/http.rs`, add `POST /listen/text` accepting `{ transcript: string, source: string }`. Calls `intent_from_text`, then runs the same `execute_voice_play` / `execute_voice_post_action` plumbing.
- [ ] 7.4 If the LLM returns null tool call or a refusal-shaped response, return HTTP 422 with `{ error: { kind: "escalate_to_tier3" } }` so the satellite knows to re-issue with audio.
- [ ] 7.5 Emit `orch.intent.text` span with `prompt_tokens`, `completion_tokens`, `outcome` (`tool_call` / `null` / `refusal`).
- [ ] 7.6 Tests in `crates/radiobox-orchestrator/tests/listen_text_endpoint.rs`: golden-fixture transcripts → tool calls; refusal-shaped LLM response → 422 with the expected error kind.

## 8. Orchestrator — `/listen` extension with transcript hint + audio+text Gemma (vm)

- [ ] 8.1 Extend the existing `/listen` multipart handler to accept an optional `transcript` field. Backward-compatible: today's WAV-only callers continue to work.
- [ ] 8.2 In `crates/radiobox-voice/src/lib.rs`, modify the existing `intent_from_audio` to optionally include a transcript hint in the user/system message. Use the prompt template confirmed in spike 0.3.
- [ ] 8.3 When the transcript is present, emit `orch.intent.audio_text` instead of `orch.intent.audio` so we can distinguish the two paths in span analysis.
- [ ] 8.4 Tests:
  - Existing `/listen` audio-only fixtures still pass (`tests/level3_cli.rs`, `tests/level4_e2e.rs`).
  - New test: `/listen` with transcript on the silent-refusal fixture from `project_voice_audio_refusal.md` returns a tool call, not a refusal.
  - New test: `/listen` with transcript that disagrees with the audio (e.g. transcript says "play Radio 1" but audio says "play Radio 4") — assert behaviour matches the prompt-template intent (audio is ground truth; transcript is a tie-breaker).

## 9. Observability — span types and rank_path values (vm + satellite)

- [ ] 9.1 Add new span types to the `radiobox.span/v1` schema documentation: `wake.asr`, `wake.asr.warmup`, `wake.endpoint`, `wake.regex`, `orch.intent.text`, `orch.intent.audio_text`. Existing `orch.intent` (audio-only) renamed to `orch.intent.audio` for symmetry — pre-production, no compat shim.
- [ ] 9.2 Extend the `rank_path` enum with `regex_fast_path`, `text_only`, `audio_with_transcript`, `audio_only_fallback`. Every turn carries one value as the top-line latency-tier indicator.
- [ ] 9.3 Update `scripts/analyze_spans.py` (or whatever the existing latency-analysis tool is) to surface tier-mix percentages and per-tier wake-to-audio p50/p95.
- [ ] 9.4 Verify `X-Radiobox-Turn` propagation across all four tiers (the [Pi-side gap](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_latency_observability.md) noted in the latency memory must be closed for this change to be measurable).

## 10. Container packaging (satellite)

- [ ] 10.1 Update `satellite/Containerfile`: bake Moonshine ONNX assets, VAD ONNX asset, grammar manifest, and any new Python deps. Do not pull at deploy time.
- [ ] 10.2 Update `satellite/uv.lock` for the new dependencies.
- [ ] 10.3 Verify the wakeword container starts cleanly on Pi (cold pull → service ready) within an acceptable budget; record the new image size delta.
- [ ] 10.4 Update `deploy/satellite/quadlets/radiobox-wakeword.container` if any new device or volume mounts are required (e.g. bind-mount a writable cache for ONNX runtime). Likely no change.

## 11. End-to-end and eval (vm + satellite)

- [ ] 11.1 Extend `deploy/satellite/tests/wakeword-fixture-e2e.sh` with a Tier 1 fixture: a "play Radio 4" WAV → assert the dispatch endpoint is `/dispatch`, the resulting span has `rank_path: "regex_fast_path"`, and the resolver receives `play_live_radio { name: "bbc_radio_fourfm" }`.
- [ ] 11.2 Add a Tier 2 fixture: "play Desert Island Discs" WAV → assert `/listen/text` is hit, span has `rank_path: "text_only"`, resolver receives `play_audio` with the right name.
- [ ] 11.3 Add a Tier 3 fixture: a low-quality / accented WAV that hits the confidence floor → assert `/listen` is hit with transcript, span has `rank_path: "audio_with_transcript"`.
- [ ] 11.4 Add a Tier 4 fixture: simulate Moonshine unhealthy (env var or stub) → assert `/listen` is hit without transcript, span has `rank_path: "audio_only_fallback"`.
- [ ] 11.5 Re-run `crates/radiobox-voice/tests/eval_corpus.rs` through both text-only and audio+transcript paths; assert the same tool calls as today's audio-only path produces.
- [ ] 11.6 Capture a fresh 20-turn baseline post-deploy (matching the format in `scripts/fixtures/`) and compare wake-to-audio p50/p95 against the 2026-05-06 baseline. Update `project_latency_observability.md` memory with the new numbers.

## 12. Spec updates (mac-studio)

- [ ] 12.1 Add `openspec/specs/voice-fast-path/` with WHEN/THEN scenarios per the new capability section in the proposal.
- [ ] 12.2 Modify `openspec/specs/speech-understanding/` to include the four-tier escalation scenarios.
- [ ] 12.3 Modify `openspec/specs/wake-word-loop/` to reflect VAD-endpointed capture and the on-device transcribe + dispatch responsibilities.
- [ ] 12.4 Modify `openspec/specs/latency-observability/` to list the new span types and `rank_path` values.
- [ ] 12.5 Run `openspec validate` (or whatever the project's spec linter is) before archiving the change.
