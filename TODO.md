# Pi-local ASR fast path — work breakdown

Replaces the audio-only voice pipeline documented in
[design/DESIGN.md § Voice pipeline](design/DESIGN.md#L125) with the on-device
ASR + four-tier escalation outlined in
[openspec/changes/pi-local-asr-fast-path](openspec/changes/pi-local-asr-fast-path).

The original combined proposal is large; we ship in two slices. The Pi is not
yet in production, so Slice 1 may iterate freely on Pi without backwards
compatibility concerns once UTM has shown the approach works.

---

## Slice 1 — Prove the way forward (UTM, then Pi)

A throwaway-grade end-to-end proof. Goal is to answer "does Moonshine + regex
on the satellite produce correct tool calls fast enough to be worth the real
work?" — on UTM with WAV fixtures first, then on the Pi with a real mic.
Findings feed Slice 2; code from this slice is not expected to ship as-is.

- [ ] 1.1 Open OpenSpec proposal `pi-asr-spike` (one combined doc; the
      existing `openspec/changes/pi-local-asr-fast-path/` becomes Slice 2's
      home — see 2.1).
- [ ] 1.2 Capture a 50-utterance corpus (Jabra Chat 50 today; ReSpeaker
      XVF3800 once it arrives). Cover the ten BBC stations (long + short
      forms), the four playback verbs, "Hey Jarvis" prefix, three regional
      accents, two near-miss phrases. Commit under `satellite/spike/corpus/`.
- [ ] 1.3 Quick & dirty Moonshine Tiny ONNX runner — standalone Python script
      in `satellite/spike/`, no container changes. Measure: WER on closed-set
      tokens (target ≤ 5%), per-utterance inference time, whether the export
      exposes confidence (log-probs or proxy).
- [ ] 1.4 Validate on UTM first with the corpus as WAV fixtures (no mic
      required). Then re-run on the Pi against live mic capture; log the
      delta.
- [ ] 1.5 Smoke test Gemma audio+transcript: send a known fixture WAV to
      `gemma4:e4b` via Ollama on the Mac Studio with a transcript injected
      as a system message; assert a valid tool call (not echo, not refusal).
      Re-run the silent-refusal fixture from `project_voice_audio_refusal`
      memory to confirm the transcript hint suppresses refusal. Record the
      prompt template that works.
- [ ] 1.6 End-to-end vertical slice on UTM: VAD endpoint → Moonshine
      transcribe → regex match → POST a hard-coded `/dispatch`-shaped payload
      to the orchestrator. One station, one verb, no manifest, no escalation,
      no observability spans. Just enough to confirm the pipe is real.
- [ ] 1.7 Repeat 1.6 on Pi with live mic — confirm wake → Moonshine →
      regex → "play Radio 4" actually plays. Pi is not in prod; OK to leave
      it broken at the end of this slice.
- [ ] 1.8 Write up findings in `openspec/changes/pi-asr-spike/findings.md`
      (one page): WER, latency, confidence verdict, Gemma prompt template,
      observed gotchas. This is the input to Slice 2's design.

**Exit criterion:** WER ≤ 5% on closed-set tokens AND a fixture WAV ends up
playing the right station via the regex fast path on Pi. If either fails, the
shape of Slice 2 changes (fall back to the documented `whisper-rs` STT split,
or abandon and stick with audio-only).

---

## Slice 2 — Build the real thing

Implements the change properly: VAD endpointing, Moonshine baked into the
satellite container, grammar manifest from `radiobox-common`, orchestrator
endpoints, four-tier router, observability, eval, and the DESIGN.md update.
Replaces the existing combined proposal.

- [ ] 2.1 Reform `openspec/changes/pi-local-asr-fast-path/` against Slice 1's
      findings: trim anything spike disproved (e.g. drop confidence-aware
      branches if 1.3 found Moonshine doesn't expose it), tighten the prompt
      template using 1.5's result, lock the VAD/ASR library choices.
- [ ] 2.2 **Capture & ASR.** Replace the fixed 4000ms window
      ([satellite/src/wakeword.py:43](satellite/src/wakeword.py#L43)) with
      VAD endpointing (300ms trailing silence, 5000ms max cap, 200ms min,
      pre-roll preserved). Move capture into `satellite/src/capture.py`. Load
      Moonshine Tiny ONNX once at process start, warmed; expose
      `transcribe(wav) -> { text, confidence | None }`. Bake ONNX assets into
      `satellite/Containerfile`.
- [ ] 2.3 **Grammar manifest.** Add a verb table in
      `crates/radiobox-common` next to `stations.rs`. Add an
      `emit_grammar_manifest` binary that writes
      `satellite/assets/grammar-manifest.json`. CI:
      `make check-grammar-manifest` re-runs and `git diff --exit-code`s.
      Satellite `grammar.py` consumes the manifest; `match()` requires both
      a verb and (where needed) an entity, no partial matches.
- [ ] 2.4 **Orchestrator endpoints.** Add `POST /dispatch { tool, params,
      transcript }` and `POST /listen/text { transcript, source }` in
      [crates/radiobox-orchestrator/src/http.rs](crates/radiobox-orchestrator/src/http.rs);
      route through existing `execute_voice_play` /
      `execute_voice_post_action`. Extend `/listen` with an optional
      `transcript` form-field (additive — today's WAV-only callers still
      work). Neither new endpoint is exposed via `/mcp/tools`.
- [ ] 2.5 **Voice paths.** In `crates/radiobox-voice`, add
      `intent_from_text(transcript)` (text-only Gemma, `keep_alive: 24h`)
      and extend `intent_from_audio` to optionally include a transcript hint
      using the prompt template confirmed in Slice 1.5. On null/refusal from
      `/listen/text`, return HTTP 422 `{ error: { kind: "escalate_to_tier3"
      } }`.
- [ ] 2.6 **Four-tier router** in `satellite/src/dispatch.py`: Tier 1
      `/dispatch` if Moonshine confident + regex match; Tier 2 `/listen/text`
      if confident + regex miss; Tier 3 `/listen` with WAV+transcript on
      low-confidence ASR or Tier 2 422 escalation (single retry); Tier 4
      `/listen` audio-only when Moonshine is unhealthy. Health surface:
      extend satellite `/health` with `{ asr: { ready,
      last_inference_age_ms, recent_error_rate } }`.
- [ ] 2.7 **Observability.** Add spans `wake.asr`, `wake.asr.warmup`,
      `wake.endpoint`, `wake.regex`, `orch.intent.text`,
      `orch.intent.audio_text`. Rename existing `orch.intent` →
      `orch.intent.audio`. Extend `rank_path` enum: `regex_fast_path`,
      `text_only`, `audio_with_transcript`, `audio_only_fallback`. Verify
      `X-Radiobox-Turn` propagates through all four tiers (closes the
      Pi-side gap noted in `project_latency_observability` memory).
      Update `scripts/analyze_spans.py` to surface tier-mix and per-tier
      p50/p95.
- [ ] 2.8 **Tests.** Unit tests for grammar (parameterised across stations,
      verb-only commands, negative cases). E2E fixtures for each tier:
      "play Radio 4" → Tier 1; "play Desert Island Discs" → Tier 2;
      low-quality WAV → Tier 3; Moonshine-unhealthy stub → Tier 4. Re-run
      `crates/radiobox-voice/tests/eval_corpus.rs` through text-only and
      audio+text paths and assert the same tool calls. Silent-refusal
      fixture from `project_voice_audio_refusal` now produces a tool call
      (and update that memory).
- [ ] 2.9 **Specs.** Add `openspec/specs/voice-fast-path/`. Modify
      `speech-understanding`, `wake-word-loop`, `latency-observability`.
      Run the project's spec validator before archiving.
- [ ] 2.10 **Deploy.** Pi cold-pull + UTM smoke; record image-size delta;
      don't regress the recent audio fix (commit 9c2280a). Capture a fresh
      20-turn baseline post-deploy and compare wake-to-audio p50/p95 against
      the 2026-05-06 baseline. Update `project_latency_observability`
      memory.
- [ ] 2.11 **DESIGN.md.** Rewrite [§ Voice pipeline](design/DESIGN.md#L125)
      to describe the four-tier shape as the target (not a fallback note).
      Update [§ Data flow](design/DESIGN.md#L64) step 2 to reflect on-device
      ASR. Touch the architecture diagram caption (line 18), the language
      and decision tables (lines 164, 186), and the gaps section (line 411)
      to remove the "Gemma audio-encoder untested" and reasoning-token
      gaps where they no longer apply.

**Exit criterion:** routine "play <station>" / "stop" hits Tier 1 with
sub-1.5s wake-to-audio; on-demand commands hit Tier 2 with materially lower
latency than today; tier-mix is measurable in spans; DESIGN.md describes the
new target shape.
