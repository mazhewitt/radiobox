## Why

On the fixed, unattended kitchen Pi a container can wedge while still `active (running)` under systemd — the box looks healthy and isn't, and nobody SSHes in to recycle it. The wakeword watchdog (archived `2026-06-03-wakeword-self-healing-audio-loop`) proved the fix: a Quadlet `HealthCmd` whose failure kills the container so systemd's existing `Restart=` policy recovers it. That pattern currently exists on exactly one of nine containers. This change generalises it to the three remaining first-party HTTP services so the whole voice surface self-heals, not just wake-word capture.

This is member #3 of the [self-healing-unattended-operation] epic (the audio-tee portion is dropped — see Impact). Phase 3 (on-VM containers / Quadlet); deployment targets are the Pi (prod) and UTM (dev mirror).

## What Changes

- Add the wakeword `Health*` stanza to three Quadlet templates — orchestrator (`:8080`), resolver (`:3000`), piper/tts (`:8091`) — copied verbatim with only the port changed:
  - `HealthCmd=curl -fsS --connect-timeout 3 --max-time 10 http://127.0.0.1:<port>/health`
  - `HealthInterval=15s`, `HealthRetries=2`, `HealthStartPeriod=30s`, `HealthOnFailure=kill`
- The restart-storm guards (`Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`) already exist on all five first-party templates — **only the `Health*` stanza is new**; no `[Service]` changes.
- Resolver probes `/health` (always HTTP 200 while alive), **never** `/status` (which 503s on browser-unavailable) — so a VPN/browser degradation does not trigger a restart loop.

No application code changes: all three services already expose `/health`.

## Capabilities

### New Capabilities
- `container-self-healing`: every long-running first-party container carries a liveness healthcheck wired to auto-restart, so an "alive but dead" process recovers without an operator. Distinct from `device-health` (operator-pull, side-effect-free) and `vm-service-health` (routing input) — this is the closed-loop recovery layer those two lack.

### Modified Capabilities
<!-- none — the per-service /health endpoints already exist and are unchanged -->

## Impact

- **Quadlet templates** (`deploy/ansible/roles/quadlet_install/templates/`): `radiobox-orchestrator.container.j2`, `radiobox-resolver.container.j2`, `radiobox-piper.container.j2` gain a `Health*` stanza. Mirrors `radiobox-wakeword.container.j2`.
- **Deploy gate**: touches Quadlet templates, so `make test-from-scratch-deployment` must pass before merge (per CLAUDE.md).
- **No code, no API, no dependency changes** — orchestrator `/health` ([crates/radiobox-orchestrator/src/http/mod.rs:35](../../../crates/radiobox-orchestrator/src/http/mod.rs#L35)), resolver `/health` ([resolver/src/index.ts:233](../../../resolver/src/index.ts#L233)), and tts `/health` ([tts/src/main.rs:17](../../../tts/src/main.rs#L17)) are consumed as-is.

### Out of scope (deliberate exclusions)
- **audio-tee** — deprecated; the `direct-48k` `xvf_audio_profile` is replacing it. We do not add a healthcheck to a daemon being removed. (It is also `Network=none` with no HTTP surface, so it would need a bespoke heartbeat-file probe — wasted effort on a dead path.)
- **librespot drift** ([librespot-connect-session-drift] / epic member #4) — stays its own future change. Exploration found it does **not** fit the in-container probe pattern: it is an upstream `giof71/librespot` image we do not control, and the only authoritative drift signal (a `transfer` command returning 500) is observable solely through the orchestrator's Spotify Web API session, not from inside the container. Its recovery is orchestrator-reactive (on transfer-500 → restart the sibling unit), a different mechanism carrying genuine reproduction unknowns.
- **gluetun** (own internal healthcheck) and **bbc-chromium** (lifecycle owned by resolver) — left as-is, as in the scratch triage.
