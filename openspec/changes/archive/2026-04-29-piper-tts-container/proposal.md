## Why

After slice 7, BBC playback is local to the device through the resolver-owned mpv path, but spoken responses are still missing from the local audio loop. Slice 8 adds Piper so the orchestrator can produce audible confirmations and errors from the same device before the wake-word loop lands in slice 9.

This is Phase C / Slice 8 from `TODO.md`. It targets the dev VM first, using the same Podman + Quadlet deploy shape that will later move unchanged to the Pi in slice 10.

## What Changes

- Add a Piper-based TTS service running in the root netns as a Podman Quadlet-managed container with explicit `/dev/snd` passthrough.
- Add an orchestrator-side `tts.speak(text)` client that calls the Piper service, waits until synthesis and playback complete, and returns a typed success/error result.
- Add a small HTTP contract for the TTS service: `POST /speak { text }` blocks until playback completes, and `GET /health` reports voice/model/audio readiness.
- Wire voice-bridge flows (`/listen` and `/say`) to speak short confirmations and typed error messages when TTS is enabled.
- Keep MCP tool calls logical and non-audio-side-effecting by default; MCP responses remain the existing JSON envelopes.
- Add deployment support: Piper image build/push helper, Quadlet source, env-file generation, setup/provisioning hooks, and verifier probes.
- Add integration validation that an orchestrator-issued TTS request reaches the Piper container and plays through the VM ALSA sink when available, with `null` output retained for non-ALSA/CI environments.
- Record TTS latency in verifier or deployment output so the default voice is measurable before slice 9.

## Capabilities

### New Capabilities

- `spoken-response`: Orchestrator-facing contract for local speech synthesis, blocking playback, typed failures, and voice-bridge confirmation/error behavior.
- `tts-packaging`: Piper container image, Quadlet unit, `/dev/snd` passthrough, env configuration, deployment, and verifier coverage.

### Modified Capabilities

- `mcp-tool-surface`: Voice bridge endpoints (`/listen`, `/say`, `/voice/warmup`) gain optional spoken response side effects and health reporting while MCP tool envelopes remain JSON-first and URL-free.
- `speech-understanding`: Successful and failed voice pipeline executions may invoke spoken confirmations/errors after command execution; speech understanding still does not duplicate tool dispatch or playback.

## Impact

- **Code:** Adds a small TTS service directory or crate/module for Piper HTTP wrapping; adds an orchestrator TTS client and config (`RADIOBOX_TTS_URL`, `RADIOBOX_TTS_ENABLED`, optional audio output/voice knobs); updates `/listen` and `/say` flow completion/error paths.
- **Deploy:** Adds Piper Containerfile, build/push script, `radiobox-piper.container`, env file at `/etc/radiobox/piper.env`, `AddDevice=/dev/snd`, setup/provisioner install steps, and verifier probes.
- **Dependencies:** Adds Piper runtime and one default voice model asset to the Piper image or provisioned host cache. No cloud dependency is introduced.
- **Runtime:** Piper runs in the root netns because it needs local speaker access and no VPN. Resolver/mpv remains the BBC playback owner in the `bbc` netns.
- **Tests:** Adds contract/unit tests for the orchestrator TTS client, voice endpoint behavior, and deployment verifier coverage. Live audible validation is VM ALSA where present; CI uses a no-audio/null path.
