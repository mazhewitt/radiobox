## Context

The wake-detect flow on the Pi satellite today is:

1. OpenWakeWord fires above threshold.
2. Satellite POSTs `/listening/start` to the orchestrator (orchestrator pauses the resolver via mpv IPC).
3. Satellite plays `sounds/canned/boop.wav` **synchronously** on the canned-ack sink and `sounddevice.wait()`s until it drains.
4. Satellite opens the VAD-endpointed capture (`RADIOBOX_WAKE_CAPTURE_MS=4000`, `RADIOBOX_WAKE_VAD_TAIL_MS=300`, `RADIOBOX_WAKE_VAD_NO_SPEECH_MS=1000`).
5. On `speech_seen=true` → dispatch WAV to `/listen`, play a random post-capture canned ack in parallel.
6. On no-speech bail → log `wake.no_speech`, return to listening, **no audible cue**.

The pre-capture boop is doing two jobs that are now in tension:

- **Affordance**: "we heard the wake word, speak now" — useful when the user said only "hey jarvis" and is waiting.
- **Pacing barrier**: forces a ~250 ms gap between the wake word and the capture start, which incidentally hides the fact that ASR doesn't see anything before capture-open.

The pacing barrier is what blocks one-shot phrasing. A user who says "hey jarvis play radio 4" without a pause has their command interrupted by the boop, and even if they kept talking past it the boop tone would be in the captured WAV. The hardware route — ReSpeaker XVF3800 with hardware AEC (per memory `project_hardware_respeaker_xvf3800`) — makes barge-in detection physically tractable, but the satellite software path still gates the user behind the boop.

We want a single policy: **always duck, immediately listen, late-cue only if nothing arrives**.

## Goals / Non-Goals

**Goals:**

- One-shot capture: "hey jarvis play radio 4" said in one breath is captured and dispatched with no audible interruption.
- Single state machine across idle / music / chime / TTS — the satellite no longer branches on resolver state before deciding whether to play a cue.
- The boop becomes informational ("still listening?") on no-speech, preserving the existing affordance for users who pause after the wake word.
- The duck path (orchestrator → resolver pause) stays unchanged; only the satellite-local cue timing moves.
- Post-capture canned ack (`right_you_are` etc.) keeps its current trigger — `speech_seen=true` — so positive confirmation still fires after a real command.

**Non-Goals:**

- No change to `/listening/start`, `/listen`, or `/play-canned/<id>` contracts.
- No change to AEC hardware configuration in this change — XVF3800 routing is in flight separately under Slice 9. We document the **requirement** that the AEC reference stream include ducked playback, but we do not re-route it here.
- No change to ASR backend (whisper-MLX `base.en` per memory `project_followup_asr_pivot`).
- No change to the post-capture canned ack manifest.
- No change to fixture mode (already skips the pre-capture cue per existing spec).

## Decisions

### D1: Boop fires *after* no-speech bail, not before capture

**Decision**: Remove the synchronous boop play before `cd.open_capture()`. On no-speech bail, fire the boop on the canned-ack sink **before** returning to the wake-listening state.

**Why**: A late cue is sufficient affordance for the "I said wake-word only" case, and removing the pre-capture barrier is what unlocks one-shot phrasing. The user-perceived latency from wake-word to "system noticed me" is the same (~150 ms boop), it just appears at a different point depending on whether they spoke.

**Alternatives considered**:

- *Keep boop pre-capture and detect overlap*: parse the captured WAV for boop residue and trim. Brittle, adds DSP cost, doesn't help with mic AEC.
- *Conditional pre-capture boop based on resolver state*: skip the boop only when resolver is `idle`. This still doesn't help the most common case (music playing → "hey jarvis play radio 4" interrupted by boop), and adds a state-driven branch we're trying to delete.
- *Make boop optional via env flag*: pushes the decision to deploy-time config; same code path complexity, worse UX consistency across deployments.

### D2: Capture opens immediately on `/listening/start` resolution

**Decision**: After `_post_listening_start()` returns (with `paused:true`, `paused:false`, or after timeout), open the capture stream with no synchronous audio interlude.

**Why**: The duck happens server-side via mpv IPC — by the time `/listening/start` resolves (typically <100 ms), playback is already paused/ducked. Opening capture immediately means the leading edge of a barged-in utterance is on the wire.

**Trade-off**: If `/listening/start` times out (default 500 ms) we still open capture, but the music is still playing at full volume — same as today's failure mode. No regression.

### D3: Pre-capture ring buffer includes the wake phrase; strip it on the orchestrator post-ASR

**Decision**: The satellite's audio capture path SHALL retain a rolling buffer large enough to include the full wake phrase plus a margin (default `RADIOBOX_WAKE_PREROLL_MS=1500`, ~600 ms wake phrase + ~900 ms margin). When the VAD-endpointed capture opens, it SHALL prepend the buffer slice **from `wake_detect_time - RADIOBOX_WAKE_PREROLL_MS`** onward to the captured WAV. The wake phrase is therefore present in the dispatched WAV. The orchestrator SHALL strip the wake phrase from the ASR transcript before passing it to the LLM (see `speech-understanding` delta).

**Why**: OpenWakeWord can fire anywhere from mid-trigger to ~150 ms after the trigger phrase ends — pinning "the moment the wake phrase ended" reliably is hard. Including the wake phrase in the WAV eliminates that ambiguity entirely: Whisper transcribes the lot, and a deterministic string-strip on the orchestrator removes the wake portion before the LLM sees the prompt. This also makes leading-consonant clipping impossible by construction — the wake phrase becomes a natural lead-in for the ASR.

**Alternatives considered**:

- *250 ms preroll from wake-detect timestamp, wake phrase excluded* (original design): requires knowing exactly when the wake phrase ended; brittle, and risks clipping "play" → "ay" if the trigger fires late.
- *Open capture continuously and slice on wake fire*: simpler in concept, but doubles RAM/CPU and requires a continuous-write WAV pipeline we don't have today.

**Strip placement**: the strip lives on the orchestrator (in Rust), post-ASR, pre-LLM. ASR (whisper-MLX on Mac Studio) and the LLM call already live there, the wake-phrase config is orchestrator-side, and the LLM tolerates "hey jarvis play radio 4" as a degraded fallback if the strip ever misses, so a missed strip is not load-bearing.

**Strip pattern**: case-insensitive regex anchored at the start of the transcript, matching common wake variants and mis-transcriptions:
- `^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*` (initial pattern)
- Failure-to-match SHALL fall through with the unstripped transcript; log a `wake.strip_miss` diagnostic at DEBUG.

**Cost**: 1500 ms of mono 16 kHz 16-bit PCM = 48 KB. Negligible bandwidth. Extra Whisper work for ~600 ms of wake audio: 30–50 ms on the Mac Studio at base.en (per memory `project_followup_asr_pivot` — 38 ms for the full utterance today, so a small relative increase).

### D4: Late-boop fires at the existing no-speech threshold, no new env knob

**Decision**: The late-boop SHALL fire on the same `wake.no_speech` bail path that exists today, with the threshold lowered from 1500 ms to **1000 ms** (`RADIOBOX_WAKE_VAD_NO_SPEECH_MS=1000`). No new separate threshold.

**Why**: The semantic is "you said the wake word but nothing followed" — that's exactly the no-speech bail. Splitting "wait for boop" and "give up listening" into two separate thresholds adds knobs without UX gain. 1500 ms felt long for "still listening?" feedback; 1000 ms is a better default for the late-cue role.

**Trade-off**: 1000 ms is just past the "slow speaker" pause window. If users complain about being cut off mid-thought, raising the threshold is a single env change with no spec rewrite needed.

### D5: Reuse `sounds/canned/boop.wav`; do not commission a new asset

**Decision**: The late-boop uses the same WAV that the pre-capture boop uses today.

**Why**: The user's mental association with the tone is "Jarvis is listening." That association still holds in the new placement. A distinct asset would force two design decisions (what should it sound like, when does it fire) when we only need to ship one.

**Reversible**: If A/B testing on the Pi shows the late-boop is being misread (e.g. as a "command failed" cue), a new asset is a manifest entry + bake step. Cheap to revisit.

### D6: Audio-to-LLM path needs a decision before this change ships

**Decision (deferred — see Open Questions)**: The orchestrator currently has two LLM-dispatch paths: the ASR-first text path (whisper-MLX → strip → gemma text prompt → tool call), and a voice-to-LLM path where the captured WAV is sent directly to gemma's multimodal endpoint. With the wake phrase now present in the WAV, the audio-to-LLM path is at risk: gemma4:e4b already occasionally refuses audio inputs with "I cannot help with that" (suppressed for wakeword today), and a wake phrase prefix in the audio could either worsen that or be misinterpreted as a third-party reference.

Two options, to be decided before merge:

- **Option A — Keep the audio path, adjust prompts**: update the gemma audio-mode system prompt to expect a wake-phrase prefix in the audio and instruct the model to ignore it. Cheap, preserves the path as a fallback.
- **Option B — Retire the audio-to-LLM path**: rely solely on ASR-first dispatch (already the production path per memory `project_followup_asr_pivot` / speech-understanding's "ASR-first dispatch is observable per turn" requirement). Simpler; removes a known refusal risk; loses the audio path as a fallback for ASR errors.

Recommendation: **Option B** if the audio path's actual win rate is low (instrumentation question — we have per-turn diagnostics that should answer this). Defer until we look at the data.

**Decision (recorded 2026-05-12)**: **Option A** for this change. The audio fallback only fires when ASR returns an empty transcript (`AsrFallback::GemmaAudio`) — which is rare — so the worst case is a degraded path getting a wake-phrase prefix it can't ignore. Adding one sentence to the gemma system prompt ("If the audio begins with 'hey jarvis' / variants, ignore the wake phrase and act on the command that follows") is essentially free and preserves the fallback. Retirement (Option B) remains an option once we have data on the audio path's win rate; that work is explicitly out of scope for this change (a separate follow-up).

**Activation-buffer evidence (UTM, 2026-05-11 → 2026-05-12, n=80 turns)**: pulled from `/var/lib/containers/storage/volumes/radiobox-activations/_data` on the dev VM. Broken down by `intent.via`:

| Path                                      | Share         | Success |
| ----------------------------------------- | ------------- | ------- |
| `regex` (fast path, ASR-text-only)        | 32/80 = 40%   | 32/32 (100%) |
| `llm` with `asr != null` (text+audio multimodal) | 15/80 = 19%   | 14/15 (93%)  |
| `llm` with `asr == null` (audio-only fallback)   | 8/80 = 10%    | 8/8 (100%)   |
| `none` (router miss — noise: "[blank_audio]", "thank you", "what's the weather"…) | 25/80 = 31%   | 0/25 (errors as expected) |

The audio-only fallback fired in ~10% of turns and succeeded every time. That's a meaningful rescue rate for the failure mode it exists for (ASR returning nothing), so retiring it would degrade the system on roughly 1 in 10 turns. Option A keeps the fallback and adds the wake-phrase hint to the prompt; the cost is one sentence in the system prompt. Confirmed: keep the audio path, prompt-adjust.

Caveats on the evidence:
- The 80-turn sample is from one dev VM over ~24 h; production Pi traffic would give a more representative win rate.
- 74 of the 80 records pre-date the skills-router migration (`skill="monolithic"`); only 6 records are post-router. The success-rate signal is from the legacy path; the post-router path may differ once it has comparable volume. Re-run after a week of post-deploy Pi data before considering Option B retirement.
- The historical records have the wake phrase stripped from the *capture* (pre-unified-barge-in), so they don't measure how gemma handles wake-phrase-in-audio. The prompt update is preventive, not curative.

### D7: AEC reference stream requirement is asserted in the spec, not changed in code

**Decision**: The `wake-word-loop` spec SHALL include a requirement that, in `alsa` mode with hardware AEC available, the AEC reference stream used during VAD capture include the **post-duck** playback level, not the pre-duck level. Implementation lives in Slice 9 (XVF3800 wiring).

**Why**: Today, ducked-but-audible music polluting the captured WAV is a known issue in the abstract; we don't have a measurement yet because the XVF3800 isn't wired. Asserting it in the spec means Slice 9 has a hard requirement to satisfy, and the unified-barge-in flow doesn't pretend to solve it.

## Risks / Trade-offs

- **[Risk] Users with slow speech experience a worse "did it hear me?" gap**: the boop now fires after ≥1500 ms of silence, where today it fires immediately. → Mitigation: ship behind no flag (single policy), monitor for complaints, lower `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` to ~800 ms if needed without changing the spec.
- **[Risk] Pre-capture ring buffer adds capture latency variance**: ring buffer read + concat happens on a thread that previously was idle. → Mitigation: 250 ms of mono 16 kHz is 8 KB, concat is a `bytes.join` on the existing capture thread. Bench on Pi to confirm <5 ms.
- **[Risk] AEC reference is wrong → ducked music leaks into ASR → garbled transcriptions**: same risk that exists today during the post-pause capture window (just less audible because music was paused, not ducked). → Mitigation: spec requirement on XVF3800 reference routing; until Slice 9 lands, `alsa` mode still **pauses** (not ducks), so the risk is bounded by current behaviour.
- **[Trade-off] Loss of immediate acknowledgement**: when a user speaks "hey jarvis" and then thinks for a moment, there's no audible confirmation for 1.5 s. → Accepted: this is the price of one-shot phrasing, and the late boop preserves the affordance for the deliberating user.
- **[Risk] Fixture-mode E2E tests that assert on boop ordering break**: existing fixture scenarios reference "boop plays before capture". → Mitigation: spec deltas explicitly reword these scenarios, tasks.md includes test updates.

## Migration Plan

This is a single-deploy-target change (satellite container, baked into the Pi+UTM Quadlet stack). No data migration, no rollback ceremony.

1. Land spec deltas and satellite code change behind no flag.
2. Ship via `make deploy-utm` first (UTM mirrors Pi per memory `feedback_pi_mirrors_utm`).
3. Validate one-shot capture in `alsa` mode on UTM: "hey jarvis play radio 4" must complete without boop and without leading-syllable clipping.
4. Validate late-boop on `alsa` mode: "hey jarvis" alone must produce a boop after ≤1.5 s.
5. Validate no regression on "hey jarvis stop while music plays" (existing fixture and live E2E both pass).
6. `make deploy-pi` once UTM is green.

Rollback is a satellite container image revert (per-service image tags from commit `46f84c7`).

## Open Questions

1. **Ring-buffer depth default**: 250 ms is a guess at the gap between OpenWakeWord trigger and end-of-wake-word audio. Should be measured on the XVF3800 once wired — may want 400–500 ms. Treated as an env knob (`RADIOBOX_WAKE_PREROLL_MS`) so we don't re-spec on each tweak.
2. **AEC reference routing on XVF3800**: out of scope for this change; tracked in Slice 9. The spec requirement is documented here so Slice 9 inherits it.
3. **Does the pre-capture ring buffer need to span the entire wake-word window?** OpenWakeWord typically fires near the end of the trigger phrase, but in noisy conditions the trigger may be later. We default to 250 ms preroll *from wake-detect time*, not "include the wake word itself" — ASR doesn't need "hey jarvis" in the WAV.
4. **Late-boop volume parity with ducked music**: if music is ducked (not paused) per Slice 9, the late-boop on the canned-ack sink should still be clearly audible. Test once XVF3800 is wired.
5. **Audio-to-LLM path: prompt-adjust or retire?** (see D6). Decide before merge based on per-turn diagnostics for how often the audio path is currently used and how often it produces a better outcome than the ASR path.
