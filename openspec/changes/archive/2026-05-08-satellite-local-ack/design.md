## Context

The wake-to-confirm waterfall on the Pi (measured 2026-05-08, 23 real wake turns) breaks down roughly as:

| Gap | What's happening | Measured |
| --- | --- | --- |
| A: speech-end → ack audible | VAD tail (~300 ms) + WAV upload + orchestrator → Piper render → Pi playback | ~1.5 s |
| B: ack → resolver "Searching" | most of `voice.intent`, then 1500 ms `SEARCHING_ANNOUNCE_AFTER` | ~5–7 s |
| C: "Searching" → first audio | resolver Tier 1/2/3 + mpv first byte | ~3–5 s |

This change only attacks Gap A. Gap B is gated by `voice.intent` (Mac Studio Ollama, gemma4:latest 8B Q4_K_M) and is tracked under separate levers (cold-start fix, model size, closed-set fast path). Gap C is resolver work and is tracked elsewhere.

The relevant runtime pieces today:

- [satellite/src/wakeword.py:54-57](../../../satellite/src/wakeword.py#L54-L57) — `EARCON_PATH` env-driven, default `/opt/radiobox/assets/boop.wav`; `EARCON_DEVICE` env-driven for the ALSA `-D` device override.
- [satellite/src/wakeword.py:248-278](../../../satellite/src/wakeword.py#L248-L278) — `play_earcon()` blocks until the boop finishes, falling back from `sounddevice` to `aplay`.
- [satellite/src/wakeword.py:414](../../../satellite/src/wakeword.py#L414) — call site immediately after wake-detect, before `vad_endpointed_capture`. The capture spec currently mandates "capture begins strictly after the earcon finishes" ([wake-word-loop spec line 197](../../specs/wake-word-loop/spec.md#L197)).
- [crates/radiobox-orchestrator/src/http.rs:411-421](../../../crates/radiobox-orchestrator/src/http.rs#L411-L421) — `ACK_PHRASES` random pick fired in a `tokio::spawn` at the top of `/listen`; calls Piper, no Pi-side coupling.
- [tts/Containerfile](../../../tts/Containerfile) — multi-stage build that downloads Piper v1.2.0 binary and pulls the pinned voice (`en_GB-northern_english_male-medium`) into the runtime image. Voice files live under `/piper/` inside the container.

The audio sink that the satellite uses today is the `plug_C50` ALSA alias baked in [satellite/etc/asound.conf](../../../satellite/etc/asound.conf). The wake earcon goes through `sounddevice` first, then falls back to `aplay -D ${EARCON_DEVICE}`. The same path will play the canned ack.

Phase 3 (Pi as a Podman/Quadlet target) is the relevant phase. No tier (1/2/3) is touched.

## Goals / Non-Goals

**Goals:**

- Cut Gap A from ~1.5 s to ~0.2 s by playing a satellite-local pre-rendered ack the moment VAD signals speech-endpoint.
- Make the canned phrase set extensible without architectural change: phrases live in a TOML manifest, bake step is one Make target.
- Keep voice consistency: baked WAVs and runtime Piper output use the **same** voice, **same** Piper version, **same** model file. The `tts/Containerfile` builder stage is the single source of truth for both.
- Retire the wake earcon. The satellite plays exactly one cue per turn (the post-VAD ack), not two.

**Non-Goals:**

- Reducing `voice.intent` latency (Gap B). Closed-set fast path, model swap, keep-alive fix are tracked under separate changes.
- Orchestrator-side short-circuit for canned confirmations ("Playing Radio 4", "Stopped", "Searching"). The WAVs are baked in this change but `speak_confirm` continues to call Piper at runtime. A follow-up change can wire that.
- Programme confirmation phrases ("Playing In Our Time"). The title is dynamic and always goes through Piper.
- Run-time TTS endpoint changes. The orchestrator's `/speak` API stays as is.

## Decisions

### Decision 1: Bake at build time using `tts/Containerfile`'s builder stage, not a runtime endpoint

We use the existing `tts/Containerfile` as a build context and add a Make target that runs the Piper CLI for each phrase. The output WAVs are committed to the repo under `sounds/canned/`.

**Why:** byte-stable across machines, deterministic in CI, runs on a fresh checkout with no Pi or running service required. WAVs become reviewable as binary diffs in PRs (the `git diff` shows new/changed files; the human listens). No new runtime API surface.

**Alternatives considered:**

- *Add a `?return_wav=true` query param to the running Piper `/speak` endpoint and bake by curl-ing the live Pi.* Rejected: requires the Pi to be reachable to bake, couples build to deployment, makes CI flaky, and conflates a runtime health endpoint with a build-time tool.
- *Pre-render at first-boot of the satellite container.* Rejected: defers work to runtime where it doesn't belong, and means the WAVs aren't in source control where reviewers can listen to them.

### Decision 2: Phrase manifest is a single TOML at `sounds/canned/manifest.toml`

```toml
[acks]
right_you_are = "Right you are."
aye_alright   = "Aye, alright."
will_do       = "Will do."

[markers]
searching = "Searching."

[playback]
stopped  = "Stopped."
paused   = "Paused."
resumed  = "Resumed."

[live_radio]
playing_radio_1                  = "Playing Radio 1."
playing_radio_2                  = "Playing Radio 2."
# … etc
```

**Why:** TOML matches the project's existing manifest convention ([sounds/manifest.toml](../../../sounds/manifest.toml)). Sections give a coarse grouping for human readers without imposing structure on consumers (the bake script flattens them; consumers index by phrase id). Adding/changing a phrase is a one-line edit + `make canned`.

**Alternatives considered:**

- *JSON.* Rejected: less readable for hand-edited configuration; we already use TOML for satellite/orchestrator config.
- *Phrases hard-coded in the bake script.* Rejected: invisible to the satellite at runtime (the satellite needs to know phrase ids), and harder to share between bake and runtime consumers.

### Decision 3: Bake target uses a podman build stage, not a host Piper install

The `make canned` target builds (or reuses) the `tts` builder image and runs `piper --model ... --output_file ...` for each phrase inside a container. WAVs are bind-mounted out to `sounds/canned/`.

**Why:** zero host setup. The same image stage that produces the runtime Piper binary produces the build-time bake. Voice drift is impossible because the model file in the builder stage is the same file that ships to the Pi. Works on macOS and Linux equally.

**Alternatives considered:**

- *Install Piper on the host.* Rejected: macOS dev hosts wouldn't have an arm64 Piper binary that matches the Pi runtime; voice drift risk if the host's Piper version diverges.
- *Reuse the running orchestrator on the dev VM to bake.* Rejected: same coupling problem as Decision 1, plus the dev VM may have a different Piper image than CI.

### Decision 4: Satellite plays the ack on VAD endpoint, not on wake-detect

The capture flow becomes:

```
wake-detect → /listening/start (alsa mode only) → VAD-bounded capture → ack play (parallel) + /listen upload (parallel)
```

The ack plays only when the capture loop terminates with `speech_seen=True` and `no_speech_bailed=False` — i.e., the same conditions that trigger `dispatch_async`. If the VAD bails on no-speech, no ack plays (consistent with no `/listen` upload). If wake fires falsely without speech, the user hears silence, not a boop.

**Why:** the ack is feedback for "I heard you say something", not for "I heard the wake word". Pulling it off the wake-detect edge means the user gets one cue per real command, never a phantom boop.

**Alternatives considered:**

- *Keep the boop AND add the ack.* Rejected by user — two cues so close together feel cluttered, especially for short utterances ("stop").
- *Play the ack on wake-detect, before capture.* Rejected: would interfere with capture (the ack itself becomes audio on the input), and would still play on false wakes.

### Decision 5: Ack playback is non-blocking with respect to `/listen` upload

The wakeword loop spawns the ack playback in a fire-and-forget thread (or asyncio task) and immediately dispatches the captured WAV to `/listen`. The dispatch does not wait for the ack to finish playing.

**Why:** the upload is small (50 KB) and travels in parallel. Blocking on ack playback would add ~500 ms to the round-trip for no user benefit (the user can't tell whether the upload started before or after the ack finished). The ack is best-effort feedback; if it fails (audio device gone), the dispatch still happens.

**Trade-off:** if the ack and the orchestrator's confirmation TTS arrive at the same time, ALSA dmix will mix them. This is fine in practice — `voice.intent` takes ~5 s and the ack is ~1 s, so they don't overlap. Documented as an acceptable edge case.

### Decision 6: Random ack selection happens on the satellite

The satellite picks one of the three ack WAVs uniformly at random per turn. The orchestrator no longer makes this choice.

**Why:** the orchestrator's `ACK_PHRASES` block is deleted entirely, removing one source of TTS calls. The satellite already needs to know the canned phrase set to play it, so adding the selection logic here is free.

## Risks / Trade-offs

- **False wake without speech now produces silence instead of a boop.** → Mitigated by the existing VAD `no_speech_ms` bail-out (default 1500 ms) and the `wake.dispatch` span which still records the wake event. If false-wake debugging becomes harder in practice, we can re-enable the boop behind a debug-only env flag.
- **Voice drift if Piper is upgraded.** → Mitigated by Decision 3: the bake step uses the same image stage as the runtime Piper. A Piper version bump that changes voice characteristics will require a re-bake, which is a single `make canned` invocation tracked by the diff in `sounds/canned/`.
- **Three ack phrases is a small set.** Heavy users may notice the rotation. → Mitigated architecturally: adding phrases is a one-line manifest edit + `make canned`. The satellite's selection code reads the manifest at startup, so adding a phrase requires no satellite code change — only a re-bake. Three is a starting point; the architecture does not lock us in.
- **Pre-rendered WAVs must play through the `plug_C50` ALSA alias.** → Mitigated by re-using the same `EARCON_DEVICE` env var (renamed to `RADIOBOX_ACK_DEVICE` for clarity) and the same `play_earcon`-shaped helper. The audio sink question is therefore one variable, set once in the satellite's environment file.
- **WAV format matches Piper's default output (16-bit PCM, 22050 Hz).** → Verified at bake time: the bake script asserts each WAV's header before committing. `aplay` and `plug_C50` accept this format without transcoding.
- **CI re-bake produces identical bytes.** Piper synthesis is deterministic given the same model + same input text. → Verified by `make canned` run on two different machines as part of the rollout. If non-determinism is observed, the bake script must pin Piper's `--noise_scale` / `--noise_w` / `--length_scale` to fixed values (Piper supports this flag).
- **The satellite container image grows by ~0.5 MB.** Negligible.
- **The wake-word-loop spec is the source of truth for ordering.** Live-mode E2E currently asserts "earcon completes before capture opens" ([wake-word-loop spec line 118](../../specs/wake-word-loop/spec.md#L118)). The delta spec must replace that assertion, or the test will fail post-deploy. → Listed explicitly in tasks.md.
