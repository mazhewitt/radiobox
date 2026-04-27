## Why

Slice 4 finished containerising the VM-side stack (Gluetun, Chromium, Fastify) under Quadlet. The orchestrator is now the last bare-metal piece of the daily-driver pipeline, and the only piece still running on the laptop. Until it moves onto the VM, every later slice has an awkward shape: slice 6 (resolver consolidation) has to span two hosts, slice 7 (resolver-owned playback) cannot use the unix-socket IPC the target requires, and the MCP surface has nowhere device-local to land. Moving the orchestrator into a container on the VM closes the structural gap and inherits the slice-4 deploy mechanism without inventing anything new.

Doing the MCP tool surface in the same slice is forced by the same code: the six tool schemas are already the source of truth that Gemma sees (`crates/radiobox-voice/src/tools.rs`), but the orchestrator does not yet expose them over HTTP. Slices 6+ assume a complete MCP surface to delegate against — splitting "containerise the orchestrator" from "complete MCP" would mean shipping the container twice with two cutovers. They are one slice.

This is part of Phase C in `TODO.md` ("Migrate responsibilities onto the VM") and uses Tier 1, Tier 2, and Tier 3 paths unchanged. The orchestrator continues to hold URLs in this slice — resolver consolidation is slice 6, and the playback-ownership flip (orchestrator speaks only `play(content_ref)`) is slice 7. This slice deliberately ships the transitional shape.

## What Changes

- New `crates/radiobox-orchestrator/Containerfile` producing a statically-linked aarch64 Linux binary in a minimal runtime base. Tagged on the established dated scheme `localhost/radiobox-orchestrator:debian-trixie-<YYYYMMDD>` to match Chromium and vm-service.
- New `deploy/satellite/build-and-push-orchestrator.sh`, near-clone of `build-and-push-vm-service.sh`: cross-compile or `podman build --platform=linux/arm64`, `podman save | ssh ... podman load`, idempotent skip on tag match.
- New `deploy/push-orchestrator.sh` operator helper (per `TODO.md` cross-cutting note) wrapping image-build → load → `systemctl restart radiobox-orchestrator.service` so dev iteration on the orchestrator is one command.
- New Quadlet unit `deploy/satellite/quadlets/radiobox-orchestrator.container` installed at `/etc/containers/systemd/radiobox-orchestrator.container`. Runs in **root netns** (`Network=host`) — the orchestrator needs LAN egress to Ollama on the Mac Studio and LAN reachability from the laptop CLI; it has no business in `bbc`. Generates `radiobox-orchestrator.service`.
- New axum HTTP server in the orchestrator binary, listening on `0.0.0.0:8080` (configurable). The CLI subcommands and the HTTP handlers share a single command-execution layer — both call into the same `resolve → playback` pipeline.
- Complete MCP HTTP surface, six tools, schemas reused verbatim from `radiobox-voice/src/tools.rs`:
  - `POST /mcp/tools/play_live_radio` `{ station, heard_text }`
  - `POST /mcp/tools/play_podcast` `{ podcast, heard_text }`
  - `POST /mcp/tools/play_programme` `{ programme, heard_text }`
  - `POST /mcp/tools/search_bbc_sounds` `{ query, heard_text }`
  - `POST /mcp/tools/playback_control` `{ action, heard_text }` — action ∈ {`pause`, `resume`, `stop`}
  - `GET  /mcp/tools/now_playing`
  - `GET  /mcp/tools` — returns the canonical tool-schema array (the same JSON that ships to Gemma)
  - `GET  /health` — orchestrator readiness; reports Ollama LAN reachability and vm-service reachability without crashing if either is down
- Laptop CLI (`radiobox`) becomes a thin HTTP client. `radiobox play radio4`, `radiobox say "…"`, `radiobox listen <wav>`, `radiobox status` all hit `${RADIOBOX_ORCHESTRATOR_URL:-http://vm.local:8080}`. `radiobox listen` uploads the WAV; the orchestrator runs the voice → tool-call → resolve → play pipeline server-side. The `radiobox voice-warmup` and `radiobox voice-eval` commands stay laptop-local for dev iteration but call the orchestrator HTTP surface for the actual model interaction (eval can also still run fully laptop-local with a `--local` flag for offline iteration).
- `RADIOBOX_PLAYBACK_TARGET` defaults to `dry_run` in the orchestrator container's env file. `VmMpv` (= `mpv` on the same VM, invoked over local `ssh` or directly) is the audio path when an operator wants real audio out of the dev VM. `LocalMpv` is no longer reachable from the orchestrator (it ran on the laptop) — the slice-2 SOCKS shim is left in place but unused by the orchestrator; it is retired in slice 7. The `playback` capability's selectable-target requirement is updated to reflect this.
- Ollama LAN reachability is a soft dependency: a failed `/api/chat` call returns a typed error to the caller (CLI prints it; MCP returns 503 with a machine-readable body) but never crashes the orchestrator process.
- `radiobox-orchestrator.container` is ordered `After=radiobox-vm-service.service` and `Wants=` it (not `BindsTo=`) — vm-service restarts shouldn't tear down the orchestrator, but the orchestrator should come up after vm-service when the host boots.
- `deploy/satellite/verify.sh` adds three probes: (a) `radiobox-orchestrator.container` source present; (b) generated `radiobox-orchestrator.service` is active and Quadlet-sourced; (c) `curl -sf http://<guest-lan-ip>:8080/health` returns 200 from the laptop with the documented response shape.
- `deploy/satellite/setup.sh` installs the new Quadlet unit. `deploy/vm/deploy.sh` keeps its current scope (vm-service upgrade); orchestrator upgrades go through `deploy/push-orchestrator.sh` to mirror the per-service deploy pattern.
- **BREAKING (operator-visible only):** the daily-driver workflow shifts from "run `radiobox` on the laptop and it shells out to the VM for the browser, plays audio on the laptop" to "run `radiobox` on the laptop and it talks to the orchestrator HTTP on the VM, which plays audio on the VM (or dry-runs)." Audio fidelity from VM ALSA is acceptable-but-not-great — this is called out in `TODO.md` Slice 5 as expected. `RADIOBOX_PLAYBACK_TARGET=dry_run` is the default for most dev iteration.

## Capabilities

### New Capabilities
- `orchestrator-packaging`: how the Rust orchestrator is built, packaged, deployed, and lifecycle-managed as a Podman/Quadlet container on the VM. Mirrors `vm-service-packaging` from slice 4. Covers the Containerfile contract (statically-linked binary, minimal runtime base, no Node/Chromium), the dated-tag build/push flow, the Quadlet unit shape, the root-netns placement (`Network=host`), the LAN port-8080 exposure, the env-file mount, and the `deploy/push-orchestrator.sh` upgrade helper.
- `mcp-tool-surface`: the orchestrator's MCP HTTP surface. Defines the six tool endpoints, their request/response schemas, the canonical schema-listing endpoint, and the invariant that the schemas served here are byte-identical to the schemas shipped to the Gemma function-calling adapter. Defines error semantics for upstream failures (Ollama unreachable, vm-service unreachable, resolver failures, playback failures) so MCP clients get a typed response rather than a process crash.

### Modified Capabilities
- `playback`: the selectable-playback-target requirement no longer treats `LocalMpv` as the daily-driver default. The default for the VM-resident orchestrator is `dry_run`; `VmMpv` is the explicit audio target when the operator wants audible playback from the VM. `LocalMpv` semantics are unchanged for any laptop-resident invocation that still exists, but the spec documents that the orchestrator container does not exercise that path. (Full `LocalMpv` removal is slice 7.)
- `speech-understanding`: the existing requirement "Resolved commands SHALL be executed by the existing tier-routing and playback machinery in `radiobox-orchestrator`" is updated to reflect that the orchestrator is now reached over HTTP from the laptop CLI, with the voice → tool-call → resolve → play pipeline running server-side. The `Phase 3 gate` scenario is updated so that `radiobox listen <wav>` uploads the WAV to the orchestrator HTTP endpoint and the playback validation is against the orchestrator's playback target (dry_run in CI; VmMpv in live dev). The tool-schema-as-source-of-truth requirement is reinforced: the schemas that ship to Gemma and the schemas served at `GET /mcp/tools` come from the same module.

## Impact

- **Code:**
  - New `crates/radiobox-orchestrator/Containerfile` and `.dockerignore`.
  - New `crates/radiobox-orchestrator/src/http.rs` (or similar) with the axum router and handlers for the six MCP tools, `/health`, and `/mcp/tools`. Handlers reuse the existing `resolve::resolve` and `playback::play` paths.
  - New `crates/radiobox-orchestrator/src/server.rs` (or fold into `lib.rs`) wiring axum with shared state.
  - Tool-schema source moved/exposed: `crates/radiobox-voice/src/tools.rs` either grows a `pub fn tool_definitions_json() -> Value` that the orchestrator depends on, or the schemas migrate to `radiobox-common` so both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP side) consume from one place. The latter is preferred for clarity but the former is acceptable.
  - `crates/radiobox-orchestrator/src/main.rs` gains a `Server` subcommand that starts the HTTP listener (used as the container ENTRYPOINT) and the existing CLI subcommands switch to HTTP-client mode against `RADIOBOX_ORCHESTRATOR_URL`.
  - `crates/radiobox-orchestrator/src/voice_bridge.rs` continues to call Ollama directly from the orchestrator process; HTTP `/listen` handler invokes it.
  - `crates/radiobox-orchestrator/src/config.rs` gains `RADIOBOX_ORCHESTRATOR_URL` (CLI side) and `RADIOBOX_HTTP_LISTEN` (server side) and rejects unknown values cleanly.
  - New unit/contract tests under `crates/radiobox-orchestrator/tests/mcp_contract.rs` covering each tool's request/response shape, the `/mcp/tools` listing, and `/health` semantics. The existing `level4_e2e.rs` test stays valid (it exercises the in-process pipeline) and gets a sibling `level4_http_e2e.rs` that exercises the same pipeline over HTTP via a spawned orchestrator instance.
- **Provisioning:**
  - New `deploy/satellite/quadlets/radiobox-orchestrator.container` (root netns, `Network=host`, env-file mount, image placeholder token).
  - New `deploy/satellite/build-and-push-orchestrator.sh`.
  - New `deploy/push-orchestrator.sh` thin wrapper.
  - `deploy/satellite/provision-guest.sh` calls `install_quadlet_unit` for the new orchestrator unit; creates `/etc/radiobox/orchestrator.env` (referenced by the Quadlet) with `0640` perms.
  - `deploy/satellite/verify.sh` gains three probes (Quadlet present + Quadlet-sourced + LAN-reachable health).
- **Dependencies:** Rust cross-compile setup on the laptop (already used for the orchestrator binary today), or `podman build --platform=linux/arm64` if the build runs in-container. No new host packages on the guest beyond the slice-4 baseline. `axum` and `reqwest` (for the CLI side) are already in the workspace.
- **Daily driver:** `radiobox play radio4` from the laptop continues to work end-to-end after the cutover, but the audio sink moves from the laptop's speakers to either `dry_run` (verified-but-silent) or the VM's ALSA sink. Live radio (Tier 2 DASH), on-demand (Tier 3 browser), and podcasts (Tier 1 RSS) all work via the same code paths, just hosted on the VM. Tier 3 keeps working through Chromium.
- **Slice 6:** inherits an HTTP-MCP orchestrator on the VM that already speaks in tool-call shape. Resolver consolidation becomes "the resolver replaces the orchestrator's direct vm-service+MediaSelector calls" without having to also reshape the orchestrator's transport.
- **Slice 7:** inherits an MCP surface that already hides URLs from the public contract (only `now_playing` exposes a stream URL today, and that goes away cleanly when the resolver owns playback). Replacing LAN-HTTP with unix-socket IPC becomes a transport swap, not a contract reshape.
- **Operator workflow:** `deploy/satellite/setup.sh` provisions all four containers (Gluetun, Chromium, vm-service, orchestrator). `deploy/push-orchestrator.sh` is the everyday command for orchestrator iteration. `deploy/vm/deploy.sh` continues to be the everyday command for vm-service iteration. The laptop's `radiobox` CLI is the same surface from the user's perspective; only the URL it points at changes.
