## Context

After slice 7, the orchestrator runs in the VM root netns and delegates BBC playback to the resolver, whose mpv child runs in the `bbc` netns. The speaker path is now proven through `/dev/snd` on the Lima qemu VM (`RADIOBOX_AUDIO_OUT=alsa`) with `null` retained for non-ALSA guests and CI.

The remaining gap before the wake-word slice is spoken output. Today `/listen` and `/say` return JSON envelopes only; a real device needs short local responses for failures and confirmations. Slice 8 adds a root-netns Piper service and an orchestrator client. It does not change BBC content tiers and it does not move inference; Ollama remains a LAN dependency.

## Goals / Non-Goals

**Goals:**

- Run Piper locally in a Quadlet-managed container in the root netns with explicit `/dev/snd` passthrough.
- Give the orchestrator a blocking `tts.speak(text)` abstraction with typed errors and bounded latency.
- Use TTS from voice-bridge flows for concise confirmations and error messages.
- Keep MCP tools JSON-first; direct MCP calls must not unexpectedly speak unless explicitly routed through the voice bridge.
- Validate TTS service health, model presence, audio backend choice, and end-to-end speak latency in the satellite verifier.
- Preserve the slice-7 resolver-owned playback contract; no stream URLs or BBC tier logic move back to the orchestrator.

**Non-Goals:**

- Voice quality tuning beyond choosing and pinning one default English voice.
- Volume control, ducking, mixing, or audio focus arbitration between Piper and mpv.
- Wake-word capture or live microphone handling; that is slice 9.
- Moving orchestrator↔resolver or orchestrator↔Piper IPC to unix sockets.
- Making Piper part of the BBC resolver container or `bbc` netns.

## Decisions

### D1. Piper is a separate root-netns service, not part of the orchestrator image

Piper runs in its own container with a small HTTP wrapper that exposes `POST /speak` and `GET /health`. The orchestrator calls it through `RADIOBOX_TTS_URL` on root loopback.

This keeps the orchestrator image small and preserves the existing packaging split: Rust control plane in one container, audio synthesis runtime and model assets in another. It also avoids baking a large ONNX voice model into the orchestrator image and lets the Piper container be restarted or rebuilt independently.

Alternatives considered:

- Embed Piper in the orchestrator container. Rejected because it bloats the Rust control-plane image and couples model asset updates to orchestrator deploys.
- Shell out from the orchestrator to host `piper`/`aplay`. Rejected because slice 8 explicitly wants containerised packaging and no host-installed audio tools beyond kernel/device support.
- Put Piper in the resolver. Rejected because TTS does not need BBC VPN, cookies, or tier resolution; it belongs in the root netns next to the voice/orchestrator path.

### D2. HTTP on root loopback is the service contract

The Piper service binds `127.0.0.1:8091` inside the VM root netns. The Quadlet uses host networking and the service itself binds loopback, so it is reachable by the orchestrator but not exposed on the LAN. The orchestrator config defaults `RADIOBOX_TTS_URL=http://127.0.0.1:8091`.

This mirrors the current root-loopback resolver control style without adding shared-volume unix socket plumbing. The surface is small, local, and easy to probe from `deploy/satellite/verify.sh`.

Alternatives considered:

- Unix socket. Rejected for this slice; it adds mount/permission complexity without improving the threat model materially on the single-user VM/Pi.
- Expose Piper over the LAN. Rejected; TTS is an internal device capability, not an MCP client API.

### D3. The Piper wrapper owns synthesis and playback

`POST /speak { "text": string }` synthesises speech and plays it before returning. The wrapper enforces input size limits, writes transient WAV output under `/tmp/radiobox-tts-*`, invokes Piper with the configured model, then plays the WAV through `aplay` or the Piper-supported output path selected by `RADIOBOX_TTS_AUDIO_OUT`.

The response includes `duration_ms`, `audio_out`, `voice`, and `chars`. Errors are typed: `validation`, `model_unavailable`, `synthesis_failed`, `audio_unavailable`, `playback_failed`, and `internal`.

Alternatives considered:

- Stream PCM back to the orchestrator and let Rust play it. Rejected because it moves audio-device handling into the orchestrator and duplicates the local playback concern.
- Return a WAV path for a later playback call. Rejected because the contract should be a single blocking "speak this" operation for voice flow code.

### D4. Voice endpoints speak; MCP tool endpoints do not

`/listen` and `/say` are treated as voice bridge endpoints. When `RADIOBOX_TTS_ENABLED=true`, they may invoke TTS for concise confirmations and errors. Direct `/mcp/tools/*` calls continue returning JSON only by default, so automation clients do not unexpectedly make the device speak.

For play commands, the orchestrator speaks a short confirmation before starting BBC playback. This avoids competing with resolver-owned mpv for the same ALSA device. For pause/stop/now-playing and error paths, the orchestrator speaks after the control action or failure is known. If TTS itself fails, the original JSON response remains authoritative and includes a `tts` diagnostic field; TTS failure must not turn a successful BBC playback command into a failed command.

Alternatives considered:

- Speak after every MCP call. Rejected because MCP clients are programmatic and may poll or test endpoints.
- Speak after starting radio playback. Rejected because it intentionally overlaps Piper and mpv on the same speaker with no mixer/ducking work in scope.
- Pause active playback before every error response. Rejected as too invasive for this slice.

### D5. Audio output has an explicit TTS env knob

The Piper service reads `RADIOBOX_TTS_AUDIO_OUT`, with valid values `alsa` and `null`. The provisioner sets it from the same `/dev/snd/controlC0` detection used by the resolver: `alsa` on the qemu VM/Pi path, `null` on non-ALSA guests and CI. `null` mode still runs synthesis and reports success after discarding playback, giving deterministic CI and VM fallback behavior.

This mirrors slice 7's `RADIOBOX_AUDIO_OUT` decision while keeping TTS config separate from resolver/mpv config.

Alternatives considered:

- Reuse `RADIOBOX_AUDIO_OUT`. Rejected because resolver and TTS are separate services and may be validated independently.
- Autodetect inside the container only. Rejected because explicit provisioned env is easier to debug and audit.

### D6. Health includes TTS but does not gate orchestrator liveness

The orchestrator `/health` response gains a `tts` dependency object. It still returns HTTP 200 even if Piper is unavailable. Voice endpoints surface a typed `tts_unreachable` or `tts_failed` diagnostic when speech was requested and failed.

This matches the existing resolver/Ollama health pattern: dependency readiness is data, not process liveness.

Alternatives considered:

- Fail orchestrator startup when Piper is unavailable. Rejected because BBC playback and MCP JSON control should remain usable during TTS maintenance.

## Risks / Trade-offs

- **Risk:** Piper and resolver/mpv both want `/dev/snd`. **Mitigation:** voice play confirmations happen before resolver `/play`; pause/stop confirmations happen after the action; mixer/ducking is explicitly deferred.
- **Risk:** The default voice/model asset adds image size and build complexity. **Mitigation:** pin one default model, document the size delta, and keep voice quality tuning deferred.
- **Risk:** VM ALSA behaves differently from Pi ALSA. **Mitigation:** keep `RADIOBOX_TTS_AUDIO_OUT=null` fallback and verify real ALSA on the qemu VM where available; Pi validation stays in slice 10.
- **Risk:** TTS errors could mask the command result. **Mitigation:** TTS is best-effort for confirmations; the primary voice/MCP JSON envelope keeps the actual command status.
- **Risk:** A long or malformed text input can block the service. **Mitigation:** enforce a maximum text length, per-request timeout, and no shell interpolation when invoking Piper/aplay.

## Migration Plan

1. Add the Piper service image and local HTTP wrapper with unit tests around validation, health, and command invocation.
2. Add the orchestrator TTS client/config and wire `/health` to include Piper reachability.
3. Wire `/listen` and `/say` to call the TTS client for enabled confirmations/errors while preserving current JSON envelope behavior.
4. Add the Piper Quadlet, env file, image build/push helper, provisioner install steps, and verifier probes.
5. Run local unit/contract tests, then deploy to the dev VM and validate `POST /speak`, `/say`, `/listen`, and verifier latency probes.

Rollback is straightforward before voice endpoint wiring: stop and disable `radiobox-piper.service` and leave `RADIOBOX_TTS_ENABLED=false`. After voice endpoint wiring, setting `RADIOBOX_TTS_ENABLED=false` restores JSON-only behavior without removing the container.

## Open Questions

- Which default Piper voice should be pinned? Decision rule: choose one English voice with acceptable size and latency, not subjective quality. Voice tuning stays deferred.
- Should play-command confirmation be enabled by default once wake word lands, or only errors/non-play confirmations? Slice 8 should implement the knob and collect latency; slice 9 can refine defaults after live mic testing.
- Should TTS health include a short synthesis smoke at startup, or only verify model/device presence? Lean presence-only for `/health` and active synthesis in verifier to avoid health checks speaking unexpectedly.
