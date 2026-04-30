## Context

After slice 8, the audio loop is closed on the *output* side: the orchestrator can speak through `radiobox-piper.service`, and the resolver owns BBC playback through mpv. The *input* side is still hand-driven: `radiobox listen <wav>` is the only way to feed Gemma an utterance. There is no continuous mic capture and no wake-word path on the device.

Slice 9 closes that architectural gap and validates it through fixtures. The pieces it introduces:

- A long-running audio capture loop (live ALSA *or* fixture WAV).
- An OpenWakeWord inference loop that flags wake events on that stream.
- A short utterance-window recorder that produces a WAV per wake event.
- A POST of that WAV to the orchestrator's existing `/listen` endpoint, reusing the slice-8 voice pipeline (Gemma → tool dispatch → resolver → spoken confirmation).

**Scope boundary.** Slice 9 ends at fixture-mode CI. Real-audio integration testing moves to **Slice 9.5** (UTM VM with macOS mic + speaker passthrough). Real-hardware validation lands in **Slice 10** (Pi).

The boundary is forced by an empirical finding: Homebrew's QEMU 11 on macOS exposes only output-capable audio backends. `qemu-system-aarch64 -audiodev help` lists `none`, `coreaudio`, `dbus`, `wav`. Of those, `coreaudio` implements only `audio_init_out` (play-only), and the QEMU build does not include `pa`/`jack`/`sdl`. A duplex codec (`hda-duplex`) on this audiodev fails with `audio: Can not open 'adc' (no host audio driver)`. Lima's qemu driver has no extension point that would change this, and rebuilding QEMU from source on every dev laptop is not the right path. UTM, which can pass through CoreAudio bidirectionally via its own qemu integration, is the right place for laptop-native integration testing.

Related current state:
- Orchestrator `/listen` already accepts a multipart WAV upload and runs the full pipeline ([http.rs:334](crates/radiobox-orchestrator/src/http.rs#L334)); the slice extends it rather than introduces a new endpoint.
- Piper TTS ([tts/](tts/)) is in root netns and shares `/dev/snd` on hardware-capable hosts; capture and playback PCMs are independent on a single HDA controller.

## Goals / Non-Goals

**Goals:**
- A `radiobox-wakeword.service` Quadlet container running OpenWakeWord against either a live ALSA capture stream (when present) or a fixture WAV.
- A clean dispatch contract from the wakeword service to the orchestrator's `/listen` endpoint that carries the captured WAV plus `source=wakeword` metadata, returning the same envelope as a CLI-driven WAV upload.
- A deterministic fixture mode where the service consumes a recorded stream instead of the mic, so CI exercises the wake → capture → dispatch path without audio hardware.
- The Quadlet unit starts cleanly on hosts with no `/dev/snd` (the Lima vz CI target), exercising fixture mode end-to-end.
- A verifier probe that asserts the service is up and a fixture wake produces a successful `/listen` round-trip ending in resolver `playing`.
- A concrete deploy recipe (Containerfile, build/push helper, Quadlet, env file, provisioner step) that survives the slice-9.5 (UTM) and slice-10 (Pi) re-targetings with no structural changes — only the input mode and audio device path differ.

**Non-Goals:**
- Live mic capture validated on the dev VM. Lima with QEMU on macOS cannot deliver mic audio (no input-capable audio backend in Homebrew QEMU). Live capture is exercised in slice 9.5 on UTM and slice 10 on Pi.
- Real audible playback assertions. Slice 9 CI runs on null-audio guests; "the resolver reports state=playing" is the assertion, not "speakers emitted Radio 4".
- Latency measurement on real audio. Defers to slice 9.5.
- Pi hardware bringup or I2S/HAT-specific configuration (slice 10).
- Replacing Gemma's audio encoder with a separate STT step. If far-field accuracy is inadequate that is a follow-up; this slice ships the loop architecture and the fixture validation.
- Wake-word *training*. The slice ships a pre-trained model (`hey_jarvis` baked into the image as a placeholder); a Radiobox-specific model is future work.
- Barge-in / playback ducking. Defers to slice 9.5 where it can be measured.

## Decisions

### D1. Wakeword runs as its own Quadlet, not a sidecar in another container

**Decision:** A dedicated `radiobox-wakeword.container` Quadlet in root netns. Mic device + `/dev/snd` are passed through *when present*. It speaks only to the orchestrator over loopback (`http://127.0.0.1:<orchestrator>`).

**Why:** Mic ownership is a single-process concern; embedding it in the orchestrator container would mix Python (OpenWakeWord) into the Rust image. Embedding it in Piper would tie capture lifetime to TTS lifetime. A dedicated unit also keeps slice-9.5 / slice-10 recipes a literal replay of the dev one.

**Alternatives considered:**
- *Run inside orchestrator container.* Rejected — language boundary, image bloat, lifetime coupling.
- *Run on the host directly (no container).* Rejected — breaks the "everything is a Quadlet" pattern slices 4–8 established.

### D2. Wake → capture → POST `/listen`, not a new endpoint

**Decision:** Extend the existing `/listen` multipart contract to carry an optional `source` field (`cli` default, `wakeword` for this service) plus capture metadata (window length, wake-word confidence, model name). Same response envelope.

**Why:** The full pipeline already lives behind `/listen`. A new endpoint would duplicate Gemma dispatch, TTS confirmation, and error envelopes for no semantic difference. The `source` field is purely diagnostic — pipeline behaviour is identical.

**Alternatives considered:**
- *New `/voice/wake` endpoint.* Rejected — duplicates the pipeline and forces two parallel paths to stay in sync.
- *Wake-word service calls Ollama directly and bypasses the orchestrator.* Rejected — would split tool dispatch out of the orchestrator and break the "orchestrator is the only thing that talks to Ollama" invariant.

### D3. Capture window strategy

**Decision:** On wake, capture for a fixed window of `RADIOBOX_WAKE_CAPTURE_MS` (default 4000 ms) and POST the resulting WAV. No VAD-driven endpointing in this slice.

**Why:** A fixed window is the simplest thing that works and matches the existing single-shot `radiobox listen <wav>` behaviour. VAD adds tuning surface and a dependency without changing whether the loop closes.

**Alternatives considered:**
- *VAD-driven endpointing (e.g. webrtcvad).* Rejected for this slice. Track as follow-up if 9.5 surfaces a UX problem.
- *Stream audio chunks instead of one WAV per wake.* Rejected — Gemma's input is a single WAV.

### D4. Fixture mode is a switch, not a separate binary — and it is the slice's terminal validation

**Decision:** The wakeword service supports `RADIOBOX_WAKE_INPUT=alsa|fixture`. In fixture mode it reads a WAV file (path from env) and feeds it through the same OpenWakeWord pipeline; on detection it captures the same window from the same stream and POSTs as if it were live. Fixture mode is the only mode validated in slice 9.

**Why:** One code path. CI gets deterministic detection on a vz guest with no audio HW. Live runs in 9.5 / on Pi are exactly the same code with `alsa` selected.

**Alternatives considered:**
- *Mock the orchestrator from a Python test.* Rejected — wouldn't exercise the multipart contract or the Quadlet wiring, which are the two new things in this slice.

### D5. `/dev/snd` passthrough is conditional on host capability

**Decision:** The wakeword Quadlet declares `/dev/snd` access (and `audio` group membership) — but the unit must start cleanly on hosts where `/dev/snd` doesn't exist (Lima vz). The provisioner's audio detection (already used by Piper / resolver to choose `alsa` vs `null` mode) drives whether the device is added.

**Why:** vz CI has no `/dev/snd`. A hard `AddDevice=/dev/snd` would fail-to-start there. Pi and UTM both have `/dev/snd`; on those hosts the device is wired through normally. This is the same pattern slice 8 used for Piper.

**Alternatives considered:**
- *Always require `/dev/snd`.* Rejected — breaks vz CI.
- *Two Quadlet variants (alsa / null).* Rejected — needless surface area; conditional `AddDevice` via provisioner-templated unit is simpler.

### D6. Service does not retry; orchestrator failures surface as diagnostics

**Decision:** A failed `/listen` post (HTTP error, timeout, network error) is logged and dropped. The wakeword loop returns to listening. No retry queue, no on-disk buffer.

**Why:** Voice commands are inherently ephemeral — a failed wake from 8 seconds ago is not worth replaying. A retry queue introduces ordering and idempotency questions that don't pay back. The orchestrator already speaks failure phrases when it can (slice 8); from the user's POV, "say it again" is the natural retry.

### D7. CI target is Lima vz; hands-on dev is UTM; production is Pi

**Decision:** Slice 9 explicitly targets three deploy environments with different audio postures:

| Target | Driver | `/dev/snd` | Audio I/O | Wake input | Slice owner |
|---|---|---|---|---|---|
| Lima vz | Apple Virtualization.framework | absent | null | fixture | **slice 9** (CI) |
| UTM | qemu w/ CoreAudio passthrough | present | full | alsa (laptop mic) | slice 9.5 |
| Pi | n/a | present | full | alsa (ReSpeaker) | slice 10 |

Lima qemu (the current dev VM) is *not* a slice-9 target. It can host the wakeword container in fixture mode but adds nothing slice-9 doesn't already validate on vz.

**Why:** The QEMU/macOS audio-input dead-end (see Context) means the previously-assumed "Lima qemu = dev path" doesn't reach the live-mic milestone. Splitting the targets surfaces what each deploy environment can and can't validate, and prevents future work from blocking on a known-unsolvable QEMU limitation.

## Risks / Trade-offs

- **[Risk] Gemma 4 audio encoder underperforms on fixture-synthesized speech.** The bundled fixture is `say -v Daniel "Hey Jarvis"` + existing eval-corpus "play radio four" WAV. Gemma may parse the synthesized wake fragment as part of the command. → Mitigation: low confidence threshold for fixture-mode probe (see [verify.sh](deploy/satellite/verify.sh) ZW4); the assertion is "resolver reaches `playing` for `bbc_radio_fourfm`", which validates protocol wiring even if Gemma includes "hey jarvis" in the heard text. Real-voice fixture is a slice-9.5 deliverable.
- **[Risk] vz pivot for CI breaks Quadlets that hard-require `/dev/snd`.** Resolver and Piper currently use `AddDevice=/dev/snd` unconditionally on the Lima qemu path. → Mitigation: D5 makes audio device passthrough conditional in the wakeword unit; the same conditioning likely needs to extend to resolver and piper Quadlets for the vz CI target. Tracked as a slice-9 task (see tasks group 6).
- **[Risk] Wake-word reliability while audio is playing (echo into mic).** Not measurable in slice 9. → Mitigation: deferred to slice 9.5 on UTM with real speakers + mic. AEC/ducking decisions land there.
- **[Trade-off] No retry on dispatch failure (D6).** Simpler service, occasional dropped commands when the orchestrator hiccups. Acceptable because the user-visible recovery is "say it again."
- **[Trade-off] Synthetic fixture instead of recorded human voice.** Slice-9 CI exercises wiring, not detection quality. Recording a real-voice fixture is a tiny task in slice 9.5 once a UTM VM is up.

## Migration Plan

1. Land the Containerfile, build/push helper, and Quadlet source (already done).
2. Add the orchestrator-side `/listen` `source` field as additive (already done — default `cli`); existing CLI uploads continue to work unchanged.
3. Make `/dev/snd` passthrough conditional on host capability across the wakeword / resolver / Piper Quadlets so the stack starts cleanly on vz (slice-9 task group 6).
4. Stand up a Lima vz instance and run the fixture round-trip end-to-end. Probe ZW4 / [tests/wakeword-fixture-e2e.sh](deploy/satellite/tests/wakeword-fixture-e2e.sh) is the gate.
5. Slice 9 archives once vz fixture e2e is green.
6. **Slice 9.5** then deploys the same artifacts to UTM with macOS audio passthrough and runs live-voice validation.
7. **Slice 10** does the same on Pi hardware.

Rollback: `systemctl disable --now radiobox-wakeword.container` (or `RADIOBOX_WAKE_ENABLED=false`) returns the system to the slice-8 state. The `/listen` `source` field is additive and harmless.

## Open Questions

- **OQ1 (deferred to 9.5).** Which wake-word model performs best on real human voice? OpenWakeWord ships several pre-trained options; `hey_jarvis` is the slice-9 placeholder for the fixture path. Slice 9.5 picks the production default empirically.
- **OQ2 (resolved).** Is Lima QEMU USB-mic passthrough viable? **No** — Homebrew QEMU on macOS has no input audio backend. UTM is the laptop-native integration path instead.
- **OQ3 (deferred to 9.5).** Whether the wakeword container should expose a `/health` endpoint (symmetry with Piper) or rely on systemd unit state + log evidence. Decide once we have a real-voice run to inform what the operator wants visible.
