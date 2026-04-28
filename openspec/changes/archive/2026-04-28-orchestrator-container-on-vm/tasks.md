## 1. Schema centralisation — single source of truth (laptop)

- [x] 1.1 Move `tool_definitions()` and the six per-tool schema constructors from `crates/radiobox-voice/src/tools.rs` into `crates/radiobox-common` (e.g. `crates/radiobox-common/src/tool_schemas.rs`). Re-export from `radiobox-common::tool_schemas`.
- [x] 1.2 Update `crates/radiobox-voice/src/tools.rs` to consume the schemas from `radiobox-common::tool_schemas::tool_definitions()`. The `ToolCall` → `Command` conversion stays in `radiobox-voice` (it's voice-bridge-specific).
- [x] 1.3 Run `cargo test -p radiobox-voice`; confirm all existing tests still pass.
- [x] 1.4 Add a `radiobox-common` test that asserts the six tool names are exactly `play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing` (catches accidental renames).

## 2. Axum HTTP surface — orchestrator server mode (laptop)

- [x] 2.1 Add `crates/radiobox-orchestrator/src/http.rs` with the axum `Router` builder. Wire route handlers for the six MCP tools (`POST /mcp/tools/<name>`, plus `GET /mcp/tools/now_playing`), `GET /mcp/tools`, `POST /listen`, `POST /say`, `POST /voice/warmup`, and `GET /health`.
- [x] 2.2 Define the uniform response envelope `{ ok, tool, result, error }` and a typed error enum mapping to HTTP status codes (`validation` → 400, `unknown_entity` → 404, `*_unreachable` → 503, `*_failed` → 502, `internal` → 500). Implement `IntoResponse` for the envelope.
- [x] 2.3 Implement the six `POST /mcp/tools/<name>` handlers as thin adapters: validate request body → call the existing `resolve::resolve` and `playback::play` (or `voice_bridge`-routed equivalents) → wrap the result in the envelope. Use the `radiobox-common::tool_schemas` module both for serving the schema list at `GET /mcp/tools` and as the source for argument deserialisation shapes.
- [x] 2.4 Implement `POST /listen` (multipart WAV) and `POST /say` (JSON `{ text }`) handlers that call `voice_bridge::interpret_audio` / `interpret_text`, then dispatch the resulting `Command` through the same in-process `resolve → playback` path the MCP tool handlers use, then return the envelope with `tool`, resolved entity, and playback result.
- [x] 2.5 Implement `POST /voice/warmup` calling the existing voice-bridge warmup primitive; return `{ warmed, duration_ms }`.
- [x] 2.6 Implement `GET /health` aggregating: `orchestrator.{running,version,started_at}`, `ollama.{reachable,base_url,last_check,reason}`, `vm_service.{reachable,base_url,last_check,reason}`. Cache reachability checks for ~5s to avoid one-call-per-health storm. The endpoint MUST return HTTP 200 even when upstreams are down.
- [x] 2.7 Add `crates/radiobox-orchestrator/src/server.rs` (or fold into `lib.rs`) with shared state: `Arc<Config>`, `reqwest::Client`, optional cached Ollama-warm state. Expose `pub async fn run_server(config: Config) -> anyhow::Result<()>`.
- [x] 2.8 Add a `Server` subcommand to `crates/radiobox-orchestrator/src/main.rs` that starts the listener (`radiobox server`). This becomes the container ENTRYPOINT.
- [x] 2.9 Add `RADIOBOX_HTTP_LISTEN` (default `0.0.0.0:8080`) to `crates/radiobox-orchestrator/src/config.rs`. Reject unknown values and log the resolved listen address at startup.

## 3. Voice bridge error semantics — typed `OllamaUnreachable` (laptop)

- [x] 3.1 In `crates/radiobox-voice/src/types.rs` (or wherever `VoiceError` lives), add a `OllamaUnreachable { base_url, source }` variant if not already present.
- [x] 3.2 Update `voice_bridge::interpret_*` so that connect errors (DNS failure, connection refused, timeout against `${OLLAMA_BASE_URL}`) map to `VoiceError::OllamaUnreachable` rather than a generic anyhow error. Other Ollama errors (5xx, malformed responses) keep their existing kinds.
- [x] 3.3 Update the orchestrator's HTTP handlers and `/health` to inspect `VoiceError::OllamaUnreachable` and surface the typed `ollama_unreachable` error in the MCP envelope.
- [x] 3.4 Add a unit test that simulates Ollama being unreachable (e.g. `OLLAMA_BASE_URL=http://127.0.0.1:1` or a stub that always 503s) and asserts `/listen` returns HTTP 503 with `error.kind: "ollama_unreachable"` while the orchestrator process keeps responding to `/health`.

## 4. Laptop CLI as thin HTTP client (laptop)

- [x] 4.1 In `crates/radiobox-orchestrator/src/main.rs`, add a `client` module (or inline) that constructs a `reqwest::Client` against `${RADIOBOX_ORCHESTRATOR_URL}` with a sensible default (`http://radiobox-vm.local:8080`).
- [x] 4.2 Re-implement each existing CLI subcommand (`Play`, `Say`, `Listen`, `VoiceWarmup`, `Status`, `VoiceEval`) as an HTTP call to the corresponding orchestrator endpoint. Print the same human-readable lines the user sees today (`Resolved via {tier}: {title}`, `Stream: {url}`, `Playback: ok`, etc.) by reading fields from the JSON envelope.
- [x] 4.3 `Status` calls `GET /health` and prints a one-line summary (`orchestrator: ok`, `ollama: <reachable|unreachable>`, `vm-service: <reachable|unreachable>`).
- [x] 4.4 `VoiceEval` keeps a `--local` flag that runs the eval entirely laptop-side (against the local `radiobox-voice` crate, no orchestrator HTTP call) for offline iteration. The default `--remote` path calls the orchestrator's `/say` per WAV-mapped utterance (or a future `/voice/eval` endpoint if we add one in this slice — see Open Question Q5; default to `--local` only for this slice).
- [x] 4.5 Add a clear orchestrator-unreachable error: when the CLI's first request times out or connect-refuses, print "orchestrator unreachable at <url> — set RADIOBOX_ORCHESTRATOR_URL or start the orchestrator container" and exit non-zero.
- [x] 4.6 Confirm the laptop CLI does NOT honour `RADIOBOX_PLAYBACK_TARGET` from the laptop env — that's an orchestrator-side config now. Remove any laptop-side `Config::from_env` reads of it from the CLI path.

## 5. MCP contract tests (laptop)

- [x] 5.1 Add `crates/radiobox-orchestrator/tests/mcp_contract.rs`. Helper that spawns the orchestrator HTTP server in-process on a random port with a stubbed Ollama and stubbed vm-service.
- [x] 5.2 Test `GET /mcp/tools` returns six schemas, names match the spec, and the JSON byte-equals (after deterministic ordering) what `radiobox-common::tool_schemas::tool_definitions()` produces directly.
- [x] 5.3 Per-tool happy-path tests for `play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing`. Assert envelope shape, `ok: true`, and tool-specific `result` fields.
- [x] 5.4 Validation tests: empty body, missing `heard_text`, wrong type → HTTP 400 with `error.kind: "validation"`.
- [x] 5.5 Unknown-entity tests: `play_live_radio` with `station: "Station Xyzzy"` → HTTP 404 with `error.kind: "unknown_entity"`.
- [x] 5.6 Upstream-unreachable tests: stub vm-service to refuse connections, call `/mcp/tools/play_programme` for a Tier-3-required programme → HTTP 503 with `error.kind: "vm_service_unreachable"`. Stub Ollama to refuse, call `/listen` → HTTP 503 with `error.kind: "ollama_unreachable"`. In both cases assert the orchestrator's other endpoints (`/health`, schema list) still respond.
- [x] 5.7 `/health` tests: all-up → 200 with both `reachable: true`. Ollama down → 200 with `ollama.reachable: false`. vm-service down → 200 with `vm_service.reachable: false`. Process never exits.

## 6. Existing pipeline regression — keep `level4_e2e.rs` green (laptop)

- [x] 6.1 Confirm `crates/radiobox-orchestrator/tests/level4_e2e.rs` still passes after the slice-5 refactor (it exercises the in-process pipeline; the underlying functions are still callable as a library).
- [x] 6.2 Add `crates/radiobox-orchestrator/tests/level4_http_e2e.rs` that spawns the orchestrator HTTP server (with stubbed Ollama and vm-service) and exercises the same golden WAV fixtures via `POST /listen`. Assert the same `(tool, entity)` and URL-present invariants as `level4_e2e.rs`.
- [x] 6.3 Run `cargo test -p radiobox-orchestrator` and confirm both test files are green.

## 7. Containerfile + image build/push helper (laptop)

- [x] 7.1 Author `crates/radiobox-orchestrator/Containerfile`. Multi-stage: builder stage on `rust:1-bookworm` (or workspace-pinned Rust) with `cargo build --release --bin radiobox`; runtime stage on `gcr.io/distroless/cc-debian12` (or `debian:bookworm-slim` with `ca-certificates`) copying just the binary. `ENTRYPOINT ["/usr/local/bin/radiobox", "server"]`. `EXPOSE 8080`.
- [x] 7.2 Audit `Cargo.toml` for `reqwest` features. If anything in the workspace forces `native-tls`, switch to `rustls-tls` where possible. If a crate (e.g. an audio decoder) hard-requires `libssl3`, fall back to `debian:bookworm-slim` runtime + `apt-get install -y libssl3 ca-certificates`.
- [x] 7.3 Add `crates/radiobox-orchestrator/.dockerignore` excluding `target/`, `tests/`, `.env`, `*.log`, anything not needed at build time.
- [x] 7.4 Author `deploy/satellite/build-and-push-orchestrator.sh`, near-clone of `build-and-push-vm-service.sh`. Tag scheme `localhost/radiobox-orchestrator:debian-trixie-<YYYYMMDD>`. Build via `podman build --platform=linux/arm64` (or `cross` if QEMU is too slow — confirm slice-4 helper's choice and match it). `podman save | ssh ... sudo podman load`. Idempotent skip on existing local tag.
- [x] 7.5 Run `bash deploy/satellite/build-and-push-orchestrator.sh` against the dev VM; capture build/push logs. Confirm `podman image exists localhost/radiobox-orchestrator:<tag>` returns 0 on the guest.
- [x] 7.6 Smoke-test `podman run --rm --network=host -e RADIOBOX_PLAYBACK_TARGET=dry_run -e OLLAMA_BASE_URL=http://localhost:11434 -e VM_SERVICE_URL=http://127.0.0.1:3000 localhost/radiobox-orchestrator:<tag>` on the guest; confirm the listener binds on `0.0.0.0:8080` and `/health` returns 200.

## 8. Quadlet `.container` file in repo (satellite)

- [x] 8.1 Create `deploy/satellite/quadlets/radiobox-orchestrator.container`. `[Unit]` includes `Description=Radiobox orchestrator (Rust + axum)`, `After=radiobox-vm-service.service`, `Wants=radiobox-vm-service.service`, no `BindsTo=` or `PartOf=`. `[Container]` includes `Image=localhost/radiobox-orchestrator:__ORCHESTRATOR_IMAGE_TAG__`, `Network=host`, `EnvironmentFile=/etc/radiobox/orchestrator.env`, `ContainerName=radiobox-orchestrator`. `[Service]` includes `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. `[Install]` includes `WantedBy=multi-user.target`.
- [x] 8.2 Add a leading comment block in the `.container` file naming the source-of-truth (this repo path), the `__ORCHESTRATOR_IMAGE_TAG__` placeholder substituted at install time, and the canonical generated unit name (`radiobox-orchestrator.service`).
- [x] 8.3 Confirm the `Restart=` and `StartLimitBurst=` values match the slice-4 conventions for vm-service so cascading-failure semantics across the three units are uniform.

## 9. Provisioner — install Quadlet, prepare env file (satellite)

- [x] 9.1 Edit `deploy/satellite/provision-guest.sh`: add a call to the existing `install_quadlet_unit` helper for `radiobox-orchestrator.container`, with the image-tag substitution map.
- [x] 9.2 Add a step that creates `/etc/radiobox/orchestrator.env` (`0640`, owned by root) with the canonical defaults: `RADIOBOX_HTTP_LISTEN=0.0.0.0:8080`, `RADIOBOX_PLAYBACK_TARGET=dry_run`, `OLLAMA_BASE_URL=http://<mac-studio-lan-name>:11434` (templated), `VM_SERVICE_URL=http://127.0.0.1:3000`. Use the same `write_if_different` shape as slice-4 env-file installs.
- [x] 9.3 Add the `systemctl daemon-reload` and `systemctl enable --now radiobox-orchestrator.service` step (or fold into the existing slice-4 reload step so all four units come up together).
- [x] 9.4 Emit slice-2/3-style structured log markers (`→ writing radiobox-orchestrator.container`, `✓ skipped (radiobox-orchestrator.container already current)`, `→ created /etc/radiobox/orchestrator.env`) for every step.
- [x] 9.5 Re-run `deploy/satellite/tests/idempotency.sh`; confirm second run reports only `✓ skipped`.

## 10. Verifier probes — Quadlet source, unit active, /health reachable (satellite)

- [x] 10.1 In `deploy/satellite/verify.sh`, add a probe asserting `/etc/containers/systemd/radiobox-orchestrator.container` exists and contains the expected substituted image tag.
- [x] 10.2 Add a probe asserting `systemctl cat radiobox-orchestrator.service` references a Quadlet generator path (proves the unit is Quadlet-sourced).
- [x] 10.3 Add a probe asserting `systemctl is-active radiobox-orchestrator.service` returns `active`.
- [x] 10.4 Add a probe asserting `curl -sf http://<guest-lan-ip>:8080/health` returns HTTP 200 with the documented body shape (`orchestrator.running: true`, `ollama.reachable` and `vm_service.reachable` present and bool-typed).
- [x] 10.5 Update verify.sh failure messages to point at `journalctl -u radiobox-orchestrator.service -n 50` and `podman logs radiobox-orchestrator` for orchestrator-side failures.

## 11. deploy/push-orchestrator.sh — dev-loop helper (laptop)

- [x] 11.1 Author `deploy/push-orchestrator.sh`. Sources `deploy/lib/remote.sh` (slice-2 helper). Calls `deploy/satellite/build-and-push-orchestrator.sh`, then `ssh "$VM_SSH" sudo systemctl restart radiobox-orchestrator.service`, then a bounded health-poll against `http://<vm-lan-ip>:8080/health`.
- [x] 11.2 Document required env vars (`VM_SSH`) at the top; if any are missing, fail fast with a clear message.
- [x] 11.3 Smoke-test: change `crates/radiobox-orchestrator/src/http.rs` (e.g. add a no-op log line), run `bash deploy/push-orchestrator.sh`, confirm the new image is built, loaded, and the restarted orchestrator surfaces the change in `/health` (commit SHA or build timestamp).

## 12. Live validation on the dev VM (vm)

- [x] 12.1 From the laptop, run `bash deploy/satellite/build-and-push-orchestrator.sh`. Capture logs.
- [x] 12.2 Run `bash deploy/satellite/setup.sh` against the dev VM. Capture logs; confirm the new orchestrator Quadlet install lines appear and `/etc/radiobox/orchestrator.env` is created.
- [x] 12.3 Run `bash deploy/satellite/verify.sh`. Capture passing output for slice-2/3/4 probes plus the new orchestrator probes from §10.
- [x] 12.4 From the laptop with `RADIOBOX_ORCHESTRATOR_URL=http://<vm-ip>:8080`, run `radiobox status`. Expect `orchestrator: ok`, `ollama: <reachable|unreachable>` (depending on Mac Studio reachability from the VM), `vm-service: reachable`.
- [x] 12.5 Run `radiobox play radio4` from the laptop. Confirm the orchestrator's `dry_run` target reports success and the response includes the resolved DASH manifest URL.
- [ ] 12.6 Set `RADIOBOX_PLAYBACK_TARGET=vm` in `/etc/radiobox/orchestrator.env`, restart the orchestrator. Run `radiobox play radio4` again. Confirm BBC Radio 4 audio is audible from the VM's ALSA sink. **Deferred to slice 10:** current VM guest/container runtime has no usable ALSA playback device; slice-5 validation is satisfied by dry_run + contract/unit tests + typed-error checks + Tier-3 regression.
- [x] 12.7 Run `radiobox listen sounds/play-radio-4.wav` end-to-end (Phase 3 gate); confirm the orchestrator runs voice → tool-call → resolve → playback and returns the canonical envelope.
- [x] 12.8 Run a Tier 3 regression (an on-demand programme via `radiobox play "Desert Island Discs"` or similar). Confirm orchestrator → vm-service Tier 3 path still works through the slice-3 CDP bridge.
- [x] 12.9 Manually simulate Ollama unreachability (e.g. block the Mac Studio LAN name from the VM): confirm `radiobox listen <wav>` returns the typed `ollama_unreachable` error and the orchestrator process keeps running. Restore Ollama and confirm recovery without restart.
- [x] 12.10 Manually simulate vm-service unreachability (`sudo systemctl stop radiobox-vm-service.service`): confirm `radiobox play <on-demand>` returns `vm_service_unreachable` and `/health` reports `vm_service.reachable: false`. Restart vm-service and confirm `/health` flips back without restarting the orchestrator.
- [x] 12.11 Manually exercise `deploy/push-orchestrator.sh` with a deliberate code change (e.g. a `/health` body field). Confirm the change is visible after the push.

## 13. Documentation (laptop)

- [x] 13.1 Add an "Image build/push — orchestrator" section to `deploy/satellite/README.md`, mirroring the existing Chromium and vm-service sections.
- [x] 13.2 Document the new daily-driver flow at the top of `deploy/satellite/README.md`: laptop CLI sets `RADIOBOX_ORCHESTRATOR_URL`; `deploy/push-orchestrator.sh` is the dev iteration command; `deploy/vm/deploy.sh` continues to handle vm-service iteration.
- [x] 13.3 Update `TODO.md` Current Progress: mark slice 5 in progress / done after validation. Adjust the slice-5 description to reflect the actual landed shape (in particular: `RADIOBOX_PLAYBACK_TARGET=dry_run` default in the container; CLI is HTTP client; schemas centralised in `radiobox-common`).
- [x] 13.4 Update `DESIGN.md` Current state to reflect that the orchestrator is now containerised and VM-resident. Strike the gap "Orchestrator is on the wrong host" once landed.
- [x] 13.5 Add a brief "MCP HTTP surface" section to `DESIGN.md` (or extend the existing MCP section) describing the canonical endpoints and the response envelope. Keep it short — the spec is the source of truth.

## 14. Spec sync

- [ ] 14.1 After the change is merged and validated, run the archive workflow to merge the `orchestrator-packaging` (new), `mcp-tool-surface` (new), `playback` (modified), and `speech-understanding` (modified) deltas into `openspec/specs/`.
