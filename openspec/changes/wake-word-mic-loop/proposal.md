## Why

The voice loop is open at the input end: `radiobox listen <wav>` is the only way to drive a voice command, and there is no continuous mic capture or wake-word detection on the device. Slice 8 closed the spoken-response side; slice 9 lands the matching input architecture — wake-word service, container packaging, orchestrator `/listen` extension — and validates it through a fixture-mode round-trip in CI.

This is Phase C / Slice 9 from `TODO.md`. It terminates at e2e CI on Lima with the `vz` driver (no real audio I/O, fixture-mode wake → resolver `playing` round-trip). Live mic + speaker validation moves to **Slice 9.5** on a dedicated UTM VM with macOS audio passthrough; real-hardware validation lands in **Slice 10** on the Pi.

The narrowing is deliberate. Empirical finding: Homebrew's QEMU 11 on macOS exposes only output-capable audio backends (`coreaudio` is play-only; no `pa`/`jack`/`sdl` compiled in), so Lima with QEMU cannot deliver mic into the guest at all. UTM, which can pass through CoreAudio bidirectionally, is the right place for laptop-native integration testing — but it's a separate VM platform and out of slice 9's scope.

## What Changes

- Add a long-running wake-word service that owns the device microphone, runs OpenWakeWord against a continuous audio stream, and on detection captures a short utterance window and POSTs it to the orchestrator's existing `/listen` endpoint.
- Package the service as a Podman Quadlet container in root netns. Mic device + `/dev/snd` passthrough are conditional on the host actually exposing capture hardware: present on Pi (slice 10) and on UTM (slice 9.5), absent on Lima vz CI. The unit must start cleanly in fixture mode without `/dev/snd`.
- Provide a fixture/CI mode where the service consumes a pre-recorded WAV stream instead of live ALSA, so the wake → capture → dispatch path is exercised in tests without audio hardware. **This is the slice's terminal validation.**
- Extend the orchestrator `/listen` contract so the wake-word service can post a captured clip with metadata (capture window, wake-word confidence, `source=wakeword`) and receive the same JSON envelope returned today for CLI-driven WAV uploads. No change to the Gemma/Ollama dispatch path itself.
- Keep `radiobox listen <wav>` as a developer entry point for offline iteration; CLI uploads remain the canonical text-replayable path even after the live loop is wired in 9.5/10.
- Add deployment support: wakeword image build/push helper, Quadlet source, env-file generation (orchestrator URL, wake-word model, capture window, input mode, fixture path), setup/provisioning hooks, and verifier probes (service health, container start without audio HW, fixture wake → orchestrator → playback round-trip).
- Add a fixture round-trip integration test runnable in CI: drives the wakeword service in fixture mode against a running orchestrator + resolver and asserts the resolver reports `playing` for `bbc_radio_fourfm`.

## Capabilities

### New Capabilities

- `wake-word-loop`: device-level contract for continuous mic capture, wake-word detection, utterance-window capture, and dispatch to the orchestrator voice pipeline. Both live ALSA and fixture-WAV input modes are first-class; the spec is symmetric so the same service runs on hardware-capable hosts and on null/CI hosts.
- `wakeword-packaging`: container image, Quadlet unit (with conditional mic + `/dev/snd` passthrough), env configuration, deployment, and verifier coverage for the wake-word service.

### Modified Capabilities

- `mcp-tool-surface`: `/listen` accepts an additional `source=wakeword` form (multipart audio plus capture metadata) and returns the same `{ ok, tool, result, error }` envelope used by CLI uploads; no MCP tool changes.
- `speech-understanding`: a successful pipeline run may now originate from a wake-word-captured WAV (live or fixture), in addition to CLI WAV upload or text input; existing requirements (heard_text, entity resolution, graceful failure, warm-path latency) extend unchanged to the new source.

## Impact

- **Code:** Adds a `satellite/` Python wake-word entrypoint built around OpenWakeWord, an ALSA + fixture input loop, and an HTTP client for the orchestrator. Adds orchestrator-side handling on `/listen` for the new source metadata. No changes to the resolver, Piper, or Ollama integration.
- **Deploy:** Adds a wakeword Containerfile, build/push helper, `radiobox-wakeword.container` Quadlet, env file at `/etc/radiobox/wakeword.env`, fixture-WAV provisioning, and verifier probes (service status, optional mic device presence, fixture round-trip).
- **Dependencies:** Adds OpenWakeWord and a default wake-word model asset (baked into the image). No cloud dependency. Real audio hardware is not a slice-9 dependency.
- **Runtime:** Wakeword runs in the root netns because it talks to the orchestrator over loopback and (on hardware-capable hosts) needs the local mic. No VPN involvement. Coexists with Piper's playback in the same root-netns ALSA stack on hosts that have one.
- **Tests:** Adds a fixture-driven integration test covering wake → capture → `/listen` → resolve → play, plus unit coverage for capture-window timing and the orchestrator `/listen` source variant. CI runs on Lima vz with no audio HW; fixture mode is the only validated input path in slice 9.
- **Out of scope (deferred):** Live mic + speaker validation, latency measurement on real audio, AEC/ducking decisions — all move to **Slice 9.5** (UTM with macOS audio passthrough). Real far-field validation moves to **Slice 10** (Pi hardware).
