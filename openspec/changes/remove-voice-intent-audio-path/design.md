## Context

The voice intent LLM call currently sends both the ASR transcript and the raw WAV bytes to Ollama via the OpenAI-compat `/v1/chat/completions` endpoint, using a multimodal user message (`type: "text"` + `type: "input_audio"`). The audio leg was preserved as a disambiguation channel: if ASR mistranscribed ("oat milk" → "out of milk"), Gemma could re-hear the original WAV and still emit the right tool call.

In practice the audio leg has become a liability:

- It pins us to `gemma4:e4b` (Q4_K_M, audio-multimodal). The text-only `gemma4:e4b-nvfp4` quant is faster and cheaper but rejects any request containing `input_audio` (per memory `project_utm_nvfp4_forcing_function`, this is exactly why UTM is pinned to NVFP4 — to red-fail any straggler audio path).
- Audio chunks consume Gemma's token budget, leaving less room for richer system prompts, few-shot examples, and full tool descriptions. Several recent changes (skill picker, scoped dispatch, weather summarisation) have hit prompt-length friction that text-only would relieve.
- The audio leg has its own failure mode — Gemma returning a prose refusal ("I cannot help with that.") instead of a tool call (memory `project_voice_audio_refusal`). The scoped path already works around this with `chat_with_text_fallback` (drop audio, retry text-only on `NoToolCall`). The audio leg has become a *first attempt that frequently fails*, not a robustness backstop.

Today's `/listen` handler already has the right plumbing: an ASR fast path (whisper-MLX on Mac Studio, port 8645) drives the skills router with text, with `audio: Some(bytes)` carried alongside as a fallback. The asr-server LaunchDaemon and grpc surface are already deployed (per the `asr-server` capability spec — Mac Studio runs whisper-MLX `ggml-base.en` with `RunAtLoad=true`/`KeepAlive=true`).

The change removes the audio leg end-to-end: the voice intent contract becomes text-only, ASR becomes a hard dependency on `/listen`, and the multimodal fallback policies (`AsrFallback::GemmaAudio`, `AsrOutcome::FallThroughAudio`) are deleted.

## Goals / Non-Goals

**Goals:**

- The voice intent LLM call is text-only. `radiobox_voice::Input` carries text; `radiobox_voice::ollama::chat` sends `content: <string>`.
- `Utterance` in `radiobox_voice::skill` likewise drops `audio` so the skills router and every skill's `try_dispatch` operate on text.
- `/listen` requires ASR. ASR-unreachable surfaces as an error TTS to the user; the satellite-side wake loop is unchanged.
- Default `RADIOBOX_VOICE_MODEL` in the rendered orchestrator env switches back to `gemma4:e4b-nvfp4` (text-only). Pi inventory enables ASR (`RADIOBOX_ASR_ENABLED=true`) and points at Mac Studio. UTM's per-host model override is removed (it matches the new default).
- The `speech-understanding` spec is updated: requirements that mandate the multimodal LLM call or the `gemma_audio` fallback are removed; new requirements lock in text-only intent + ASR-mandatory + error-TTS-on-unavailable.

**Non-Goals:**

- ASR model selection. `base.en` stays; revisit from latency stats later (parked).
- Mac Studio Ollama autostart. Separate gap tracked under `project_followup_ollama_macstudio_autostart`.
- "Please repeat" UX on bad transcripts. Depends on continued-conversation/no-rewake; tracked under `.scratch/scoped-dispatch-ask-again-on-failure/` and `.scratch/continued-conversation-no-rewake/`.
- Laptop ASR autostart. Manual start is acceptable; the laptop is dev, not infra.
- Removing `Confirmation`, the canned-ack catalogue, or any TTS plumbing.
- Restructuring the skills router or the picker. Both stay; they only stop carrying bytes.

## Decisions

### D1. Text-only intent at the type-system layer, not just at the call site

**Decision:** Drop the `audio` field from both `radiobox_voice::types::Input` and `radiobox_voice::skill::Utterance`. Delete `Input::audio`, `Input::text_with_audio`, and `Utterance::with_audio` constructors.

**Why:** Removing the field is what makes the change irreversible-by-accident. If we leave the field and just stop populating it, every future skill dispatch is one line away from re-introducing the multimodal call. Per `feedback_no_backward_compat`, there are no deployed external consumers of `Input`/`Utterance` outside this workspace, so cutting cleanly is cheaper than carrying a transitional `audio: Option<Vec<u8>>` that's always `None`.

**Alternatives considered:**

- *Keep `audio` field, pass `None` everywhere*: simpler diff, but invites regressions and leaves dead serialisation surface (the `input_audio` JSON branch). Rejected — `feedback_no_backward_compat` says cut, don't shim.
- *Type-state pattern with a `TextOnlyInput` variant*: over-engineered for one consumer. Rejected — `feedback_no_overengineering`.

### D2. `ollama::chat` becomes text-only; `chat_with_text_fallback` is deleted

**Decision:** `chat` always sends `messages[1].content` as a JSON string. The multi-branch `match (&input.text, &input.audio)` collapses to a non-empty-text guard. Delete `chat_with_text_fallback` and its two tests; all four scoped skills go back to calling `chat` directly.

**Why:** `chat_with_text_fallback` exists *only* to handle the audio-prose-refusal case. With no audio in the first call, the failure mode it guards against cannot occur. The remaining `NoToolCall` cases (clean transcript, Gemma still doesn't pick a tool) are not recoverable by retry — they indicate a prompt or corpus problem and should surface as the existing aggregator-level error TTS.

**Alternatives considered:**

- *Keep the wrapper as a "retry once on transient errors" hook*: would re-purpose a method designed for one specific failure mode. Rejected — premature abstraction; add a generic retry later if/when justified.

### D3. `/listen` makes ASR mandatory; `RADIOBOX_ASR_ENABLED` and `AsrFallback::GemmaAudio` are removed

**Decision:** Delete the `if state.config.asr_enabled` fork from `post_listen`. ASR is always attempted. `AsrFallback::GemmaAudio` is removed from the `AsrFallback` enum. The `AsrOutcome::FallThroughAudio` variant is removed. The remaining outcomes are:

- `Transcribed(asr_info)` → drive the router with the transcript.
- `FallThroughText(text)` → drive the router with a placeholder text (`"audio transcription unavailable"`) when `RADIOBOX_ASR_FALLBACK=gemma_text`.
- `ServeError(response)` → return 5xx + emit the error TTS (see D4) when `RADIOBOX_ASR_FALLBACK=error`.

`RADIOBOX_ASR_ENABLED` becomes vestigial. Remove the env var and its parsing entirely; the orchestrator boots with ASR mandatory and panics at config load if `RADIOBOX_ASR_URL` is unset.

**Why:** The whole point of the change is that the audio path is gone — keeping a flag that pretends ASR is optional would mislead and would leave a "behave exactly as today" code path that no longer compiles.

**Alternatives considered:**

- *Keep `RADIOBOX_ASR_ENABLED` for emergency rollback*: would require keeping the audio path live in code (against the goal). Better: revert the change in git if rollback is needed.

### D4. ASR-unreachable user experience = error TTS via the existing canned-ack/TTS path

**Decision:** When `try_asr_fast_path` returns `ServeError` (configured `RADIOBOX_ASR_FALLBACK=error` is the new default for Pi/UTM/laptop), the orchestrator:

1. Records the activation with `Outcome::Error` and `error = "asr unavailable"` (today's behaviour).
2. Issues an error TTS through the existing TTS path. Phrase: `"Sorry, I couldn't hear you. Please try again in a moment."`
3. Returns 5xx to the satellite (today's behaviour preserved for diagnostics).

There is no new canned WAV. The phrase is short and uses Piper, since this is a low-frequency path that doesn't need a baked clip's latency floor.

**Why:** Memory `feedback_picker_as_overlay_not_replacement` notes the aggregator stays as a safety net. The aggregator is still there for *normal* turns — what's removed is the multimodal-LLM second chance when ASR fails entirely. Error TTS keeps the user informed without inventing a continued-conversation window (which depends on `continued-conversation-no-rewake`, out of scope).

**Alternatives considered:**

- *Silent 5xx*: worst UX. Rejected.
- *Bake a canned "didn't hear you" WAV*: extra deployment surface (canned-ack catalogue update, satellite asset rsync) for a rare path. Rejected — Piper TTS is fine here.
- *Defer to continued-conversation "please repeat" loop*: best UX, biggest dependency. Tracked as a follow-up.

### D5. Ansible: default model flip + Pi enables ASR + UTM override drops

**Decision:** In a single ansible commit (bundled with the code changes):

- `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`: default `radiobox_voice_model` → `gemma4:e4b-nvfp4`; default `radiobox_asr_fallback` → `error`; remove `RADIOBOX_ASR_ENABLED` line entirely.
- `deploy/ansible/inventory/host_vars/radiobox-pi.yml`: ensure `radiobox_asr_url` points at the Mac Studio gRPC server (verify the value before flipping); no need to set `RADIOBOX_ASR_ENABLED` (removed).
- `deploy/ansible/inventory/host_vars/radiobox-vm.yml`: delete the `radiobox_voice_model: "gemma4:e4b-nvfp4"` override (now the default); ASR URL stays at the laptop gateway.

**Why:** Bundling avoids a window where the rendered env still references a removed variable. The `RADIOBOX_ASR_ENABLED` line in `orchestrator.env.j2` becomes unreferenced once the Rust side drops it; removing both at the same time prevents a "missing required env var" deploy failure on either side.

**Alternatives considered:**

- *Stage the ansible flip behind the code change*: would create a deploy state where the orchestrator binary expects ASR-mandatory but the rendered env still sets `RADIOBOX_ASR_ENABLED=false`. The orchestrator would just ignore the (now-unread) var, but the unreferenced env line is noise. Rejected.

### D6. Memory updates are part of the archive step

**Decision:** The implementation tasks set the path for memory updates, but the actual delete/edit lands when archiving the change (per OpenSpec workflow). On archive:

- Delete `project_voice_audio_refusal` (the failure mode it documents no longer exists).
- Delete `project_utm_nvfp4_forcing_function` (the forcing function has served its purpose).
- Leave `feedback_picker_as_overlay_not_replacement` unchanged (aggregator stays; only the audio leg goes).

**Why:** Standard OpenSpec memory-hygiene timing — capture the intent now, execute on archive when the change has been validated in UTM + Pi.

## Risks / Trade-offs

- **Risk:** Mac Studio ASR unreachable from Pi at deploy time (DNS, firewall, port 8645 not listening) → every Pi turn fails with error TTS.
  **Mitigation:** Preflight task in the Pi deploy play does a `tcp_check` against `radiobox_asr_url:8645` before the orchestrator role runs. If it fails, the play fails fast with a clear message rather than deploying a broken orchestrator.

- **Risk:** Bad ASR transcript that Gemma audio used to rescue is now a dead turn.
  **Mitigation:** Accept the regression for now. The aggregator + picker rely on the transcript anyway; the rescue was a long-tail patch. If volumes warrant, the follow-up "please repeat" UX (depends on continued-conversation) is the correct fix.

- **Risk:** NVFP4 quant exhibits different tool-selection behaviour from Q4_K_M (different routing on edge utterances).
  **Mitigation:** UTM has been running NVFP4 since `project_utm_nvfp4_forcing_function`; any drift would have shown up in the UTM smoke history. Run `make test-utm` end-to-end as part of validation; if regressions surface, they're in scope for this change to address before archiving.

- **Trade-off:** ASR latency now lives on the critical path for every turn (not just transcript-bearing turns). Today `base.en` is ~38 ms warm on Mac Studio; this is well inside the per-turn budget but is no longer offset by skipping Gemma's audio-mode cold start. Net should still be faster on warm path because NVFP4 inference is faster than e4b multimodal. Validation includes a side-by-side latency comparison from `latency-observability`.

- **Trade-off:** ASR cold start (Mac Studio reboot or LaunchDaemon swap) now affects every turn for the cold window, not just transcript-bearing ones. Mitigated by the deployed `KeepAlive=true` LaunchDaemon and the asr-server spec's documented cold-start budget (≤ 180 s on first boot, ~2 s on warm restarts).

## Migration Plan

1. **Land code + ansible in one commit set.** Code drops audio shape; ansible flips defaults. Pre-merge: `make test-local` + `make test-utm` green. The bundled diff means there's no intermediate state where one side expects audio and the other doesn't.

2. **Deploy to UTM** via `make deploy-utm`. Run ZW6 (the live wakeword fixture) — it should pass under NVFP4 now that no caller sends `input_audio`.

3. **Pi deploy preflight.** Before `make deploy-pi`, run a one-shot `make verify-pi-asr` (new make target, see tasks.md) that does `nc -z <studio-ip> 8645` from the Pi over SSH. Refuse to deploy if it fails. (This is the "Pi → Mac Studio ASR should work but verify before deploying" item.)

4. **Deploy to Pi** via `make deploy-pi`. Run a live wake check on the kitchen Pi. Confirm: (a) wake → ASR → tool dispatch end-to-end; (b) deliberately stop the ASR LaunchDaemon and verify the error TTS plays.

5. **Rollback strategy.** `git revert` the bundled commit and re-deploy. No data migration to undo; no on-disk state changes. UTM picks up the rollback on the next `make deploy-utm`; Pi on the next `make deploy-pi`.

## Open Questions

- **Exact error-TTS phrase.** Proposal locked in "Sorry, I couldn't hear you. Please try again in a moment." Adjust during implementation if the canned-ack catalogue suggests a shorter variant; revisit if the Piper TTS rendering of the phrase is awkward.
- **Should the `gemma_text` fallback survive?** The `RADIOBOX_ASR_FALLBACK=gemma_text` mode (placeholder text → router → almost-certain aggregator misroute) has limited value once the audio fallback is gone. Default flips to `error` (per D5); `gemma_text` stays in the code as an opt-in for tests that want to exercise the router with `text=""`. Revisit deletion after the change settles.
