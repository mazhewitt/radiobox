## Context

After slice 4, the dev VM runs three Quadlet-managed containers (Gluetun, Chromium, Fastify) and the operator install path is "drop a `.container` file into `/etc/containers/systemd/`." The orchestrator is the only piece of the runtime stack still living on the laptop and the only piece without a container. Slice 5 closes both gaps in one move.

The constraint shaping this slice is that the orchestrator's HTTP surface and its container packaging are entangled: making it deployable means giving it an `axum` listener that the laptop CLI can talk to (the CLI cannot keep importing `radiobox-orchestrator` as a library once the binary lives on a different host), and that listener is the same listener MCP clients consume. Splitting "containerise" from "complete MCP" would mean two cutovers of the same artefact, and slices 6+ assume both are done. They are one slice.

Stakeholders: solo dev project. Operator workflow today is `radiobox <subcommand>` on the laptop; after this slice it is `radiobox <subcommand>` on the laptop pointing at a VM HTTP endpoint, with `deploy/push-orchestrator.sh` for orchestrator iteration. Anything that breaks `radiobox play radio4` is a problem.

The orchestrator currently exists as `crates/radiobox-orchestrator` with a binary `main.rs` (CLI), `lib.rs` re-exporting `config`, `playback`, `resolve`, `tier1_rss`, `tier2_api`, `tier3_browser`, `voice_bridge`. There is no axum router yet despite `axum` being a workspace dep in DESIGN.md. The six tool schemas live in `crates/radiobox-voice/src/tools.rs` as the source of truth shipped to Gemma; this slice formalises that they are also the source of truth for the MCP HTTP surface.

## Goals / Non-Goals

**Goals:**
- Orchestrator ships as a Podman image built from `crates/radiobox-orchestrator/Containerfile` (statically-linked, minimal runtime base), deployed via the same `podman save | ssh ... podman load` flow as Chromium and vm-service.
- A single Quadlet `.container` unit (`radiobox-orchestrator.container` → `radiobox-orchestrator.service`) manages its lifecycle in root netns on the VM. Operator-facing names mirror slice 4's `radiobox-vm-service.service` shape.
- The orchestrator binary exposes an `axum` HTTP server with a complete MCP tool surface (six tools), a `/health` endpoint, and a schema-listing endpoint at `/mcp/tools`.
- Tool schemas at `GET /mcp/tools` are byte-identical to the schemas shipped to Gemma in the voice bridge — one module, two consumers.
- The laptop `radiobox` CLI becomes a thin HTTP client. The pipeline (resolve, playback, voice) runs server-side; the CLI only marshals user input and prints results.
- `RADIOBOX_PLAYBACK_TARGET=dry_run` is the in-container default; `VmMpv` is the explicit audio target. `LocalMpv` is unreachable from the orchestrator container.
- Ollama unreachability returns a typed error to the caller and never crashes the orchestrator.
- Slice-4 invariants hold: vm-service `/health`, `/status`, `/playback/*`, and Tier 3 keep working unchanged. The slice-2 SOCKS shim is left in place but unused by the orchestrator.

**Non-Goals:**
- Resolver consolidation. The orchestrator still calls vm-service for Tier 3 directly; the resolver service does not exist yet. Slice 6.
- Playback ownership flip. The orchestrator still holds URLs and decides where to play them; the resolver doesn't own playback. Slice 7.
- Removing `LocalMpv`. The code path stays in the playback module for laptop-side dev iteration outside the container. Slice 7 deletes it.
- Cross-netns IPC changes. Orchestrator ↔ vm-service stays LAN HTTP; unix-socket IPC is slice 7.
- Moving the orchestrator into `bbc`. It needs LAN egress to Ollama on the Mac Studio and LAN reachability from the laptop CLI; root netns is the right home (and remains so all the way to slice 10).
- Adopting a container registry. Images continue to ship as `podman save | podman load` artefacts; a registry is deferred to slice 10.
- A general-purpose MCP server framework. The MCP surface is six handlers and a schema-listing endpoint. We don't pull in an MCP framework crate.
- Authentication on the MCP HTTP surface. The orchestrator listens on the LAN; treating the LAN as trusted is consistent with how vm-service already operates. Auth is a slice-10 problem (and probably a TLS-in-front problem, not an in-process one).
- Audio-quality work on VM ALSA. Acceptable-but-not-great is the contract; real audio is slice 10's hardware bring-up.

## Decisions

### D1. Orchestrator runs in root netns with `Network=host`

The Quadlet unit declares `Network=host`. The orchestrator binds `0.0.0.0:8080` on the host directly.

**Why:** The orchestrator needs (a) LAN egress to Ollama on the Mac Studio (root has direct LAN egress; `bbc` does not), (b) LAN reachability from the laptop CLI on a stable port, (c) loopback access to vm-service's `/health`, `/status`, `/playback/*` on `127.0.0.1:3000` (vm-service also runs `Network=host`, so they share the root netns loopback). All three fall out of root netns + `Network=host` for free. Putting the orchestrator in `bbc` would break (a) without delivering anything we want.

**Alternatives considered:**
- *Bridge network + `PublishPort=8080:8080`.* Works but introduces a Podman bridge for a service that has no need for netns isolation from root. vm-service made the same choice in slice 4 (D3) for the same reasons; consistency wins.
- *Run on a unix socket in root.* Tempting because slice 7 moves to unix-socket IPC anyway, but the laptop CLI is on a different host — it cannot reach a unix socket on the VM, so we'd need an HTTP front anyway. Defer the socket conversion to slice 7 when there's no laptop CLI.

### D2. Orchestrator container is the canonical source; CLI is the thin client

After this slice, the laptop `radiobox` binary is a thin HTTP client. It calls the VM orchestrator over HTTP for everything except the local-only commands (`voice-eval --local` for offline iteration). The CLI no longer imports `resolve`, `playback`, `voice_bridge` etc. from the orchestrator crate as a library at runtime — those modules execute server-side.

**Why:** Once the orchestrator lives on a different host, importing its modules into the CLI binary is meaningless. The CLI's job becomes "marshal user input → HTTP call → print response." That's a sharp boundary that survives slice 6 (resolver consolidation, no CLI change) and slice 7 (URL/playback ownership flip, no CLI change).

**Implementation shape:** the orchestrator binary grows two modes in `main.rs`:
- `radiobox server` — starts the axum listener (the container's ENTRYPOINT runs this).
- `radiobox <existing-cli-subcommand>` — formerly direct calls into `resolve::resolve` etc., now HTTP calls into `${RADIOBOX_ORCHESTRATOR_URL}/mcp/tools/...` or `/listen` etc. The same binary serves both purposes; the laptop just runs the CLI subcommands.

**Alternative considered:** *Split into two crates: a server-only crate and a CLI-only crate.* Cleaner long-term but doubles the build time and the deploy artefacts for one slice's worth of churn. The "one binary, two modes" shape is the same shape `cargo` itself uses (e.g. `cargo` vs. `cargo build`). Defer the split if it stops paying.

### D3. Tool schemas migrate to `radiobox-common`; both `radiobox-voice` and `radiobox-orchestrator` consume them

Today's tool schemas live in `crates/radiobox-voice/src/tools.rs` and are consumed by the voice bridge. The MCP HTTP surface needs the same schemas. We move them up into `radiobox-common` (or a new `radiobox-tool-schemas` if `common` feels too overloaded — judgment call during implementation) so that:
- `radiobox-voice` depends on `radiobox-common` (already true) and reads schemas from there.
- `radiobox-orchestrator` depends on `radiobox-common` (already true) and serves the same schemas at `GET /mcp/tools`.

**Why:** "Single source of truth" is a real spec invariant in `speech-understanding` ("Tool schema is the single source of truth"). Today the source of truth is `radiobox-voice/src/tools.rs`, but the MCP surface that's about to ship reads schemas from a different file means we'd have two sources and a drift risk. Centralising in `radiobox-common` makes the invariant a `cargo check` away from being verifiable: there is one `tool_definitions()` function, both crates call it, and the test suite asserts byte-identical JSON output.

**Alternative considered:**
- *Keep the schemas in `radiobox-voice` and have `radiobox-orchestrator` depend on `radiobox-voice`.* Works but inverts the dependency direction we've been keeping clean (orchestrator is higher in the stack than voice). The orchestrator depending on voice is fine for the voice-bridge call (it already does), but adding a *schema* dependency on voice means anyone touching tool schemas drags in the model-call code. Centralising in common is cleaner.
- *Generate from a shared JSON file at build time.* Adds build-script complexity for no real gain at this scale.

### D4. MCP surface shape — `POST /mcp/tools/<name>`, plus `GET /mcp/tools`

The MCP endpoints are flat:
- `POST /mcp/tools/play_live_radio` `{ station, heard_text }`
- `POST /mcp/tools/play_podcast` `{ podcast, heard_text }`
- `POST /mcp/tools/play_programme` `{ programme, heard_text }`
- `POST /mcp/tools/search_bbc_sounds` `{ query, heard_text }`
- `POST /mcp/tools/playback_control` `{ action: "pause"|"resume"|"stop", heard_text }`
- `GET /mcp/tools/now_playing`
- `GET /mcp/tools` — schema list

Request shapes match the tool-call argument shapes Gemma already produces (`station`, `podcast`, etc.). Responses are uniformly:

```json
{
  "ok": true,
  "tool": "play_live_radio",
  "result": { /* tool-specific */ },
  "error": null
}
```

…or:

```json
{
  "ok": false,
  "tool": "play_live_radio",
  "result": null,
  "error": { "kind": "ollama_unreachable" | "vm_service_unreachable" | "resolve_failed" | "playback_failed" | "unknown_entity" | "validation", "message": "..." }
}
```

HTTP status follows the error kind: `503` for unreachable upstreams, `502` for upstream-returned-bad-data, `404` for unknown entities, `400` for validation, `500` for the unknown-error fallback, `200` otherwise.

**Why:** The MCP convention this slice cares about is "tools are RPC-shaped functions named in a flat namespace, with a discoverable schema." The spec being formalised in this slice is *the orchestrator's* MCP HTTP surface, not a generic MCP-protocol implementation; tying ourselves to a specific MCP framework's wire format would be premature. The "flat `/mcp/tools/<name>`" shape is the same shape Gemma's tool calls use, which makes the voice-bridge handler trivial: it gets `{ name, arguments }` from the model and forwards to `POST /mcp/tools/<name>` with `arguments` as the body. (Even though, in this slice, the voice bridge is server-side and doesn't need to make an HTTP call to itself — it can dispatch in-process — the wire shape is what external MCP clients see and is what slice 9's voice loop will eventually use.)

**Alternative considered:** *Adopt a third-party `mcp-server` Rust crate (e.g. one of the experimental ones).* Adds a runtime dep for a six-handler surface and ties us to one project's evolving wire format. We'd have to lift it out anyway when Pi bring-up exposes the LAN MCP surface to other clients. Reject; six handlers is six handlers.

### D5. Voice bridge over HTTP — `POST /listen` and `POST /say`

The voice bridge surface is non-MCP because it accepts WAV/text input and *then* dispatches to a tool internally. The MCP tool surface is the result of voice resolution, not a competitor:

- `POST /listen` `multipart/form-data` with a WAV file → orchestrator runs `voice_bridge::interpret_audio` → tool call → resolve → play. Returns the `{ tool, args, resolved, played }` summary.
- `POST /say` `{ text }` → orchestrator runs `voice_bridge::interpret_text` → same downstream chain.
- `POST /voice/warmup` → orchestrator pings Ollama with the schema to warm the prompt cache.

These map 1:1 to the existing `radiobox listen`, `radiobox say`, `radiobox voice-warmup` CLI commands.

**Why:** `radiobox listen` was always "audio in → command out → execute." The current implementation is in-process; this slice puts an HTTP wrapper around it without changing what it does. Keeping these endpoints distinct from `/mcp/tools/*` makes the surface honest: tools are the catalogue Gemma sees; `/listen` is the integration glue between speech and that catalogue.

### D6. Image is a multi-stage build with a tiny runtime layer

The `Containerfile` uses a multi-stage shape:
1. **Builder:** `rust:1-bookworm` (or whatever stable Rust the workspace targets), `apt-get install` of any build-time deps (e.g. OpenSSL headers if `reqwest` uses native-tls; we should target `rustls` to avoid this), `cargo build --release --bin radiobox`. Cross-target is `aarch64-unknown-linux-gnu` if building on a non-ARM host.
2. **Runtime:** `gcr.io/distroless/cc-debian12` or `debian:bookworm-slim` with only `ca-certificates` installed. Copy the binary in. `ENTRYPOINT ["/usr/local/bin/radiobox", "server"]`.

**Why:** A statically-linked Rust binary in a distroless or slim base is the cheapest container in the system (target ~25MB compressed) and the most predictable. No `npm install`, no Chromium, no Node — just a binary and TLS roots.

**Alternative considered:** *Single-stage `FROM rust`.* Ships an 800MB image with the entire Rust toolchain. Reject; we already do multi-stage for Chromium implicitly (the Containerfile pulls a prebuilt Chromium image as base). Multi-stage for Rust is the canonical pattern.

**Caveat on `rustls`:** the orchestrator already uses `reqwest` for vm-service and Ollama calls. If today's workspace pulls `reqwest` with `default-features = true` (native-tls), the slim runtime would need `libssl3` installed, growing the image and the attack surface. Switching the orchestrator's `reqwest` features to `rustls-tls` (or feature-gating) is a small chore inside this slice. If it turns out to be more disruptive than expected, fall back to `debian-slim` with `libssl3` for this slice and treat the rustls migration as a follow-up.

### D7. Build/push helper mirrors the slice-4 pattern; `deploy/push-orchestrator.sh` is the dev-loop entry

`deploy/satellite/build-and-push-orchestrator.sh` is a near-clone of `build-and-push-vm-service.sh`: dated tag, `podman build --platform=linux/arm64`, `podman save | ssh ... podman load`, idempotent skip on tag match.

`deploy/push-orchestrator.sh` is a thin wrapper that calls the build/push helper and then `ssh vm sudo systemctl restart radiobox-orchestrator.service`. This is the daily-driver iteration command for orchestrator changes (per `TODO.md` cross-cutting note).

**Why:** Slice 4's build/push helper is the established pattern; cloning it for the orchestrator is faster than refactoring a shared helper and clearer for ops. The `push-orchestrator.sh` wrapper is the missing convenience: by the rule of three, once we have three deploy commands (`deploy/vm/deploy.sh` for vm-service, `deploy/push-orchestrator.sh` for orchestrator, and a future slice-7 `deploy/push-resolver.sh`), we should consolidate. This slice is the second one; not yet.

### D8. `Wants=`, not `BindsTo=`, between orchestrator and vm-service

The Quadlet unit declares `After=radiobox-vm-service.service` and `Wants=radiobox-vm-service.service`.

**Why:** `BindsTo=` would make a vm-service restart cascade into an orchestrator restart, which is wrong: the orchestrator's `/health` is supposed to report vm-service unreachability without crashing, and operators should be able to bounce vm-service without losing the MCP HTTP listener. `Wants=` says "boot vm-service alongside the orchestrator if you're starting both," which matches host-boot semantics. `After=` enforces ordering: orchestrator's first call to vm-service is unlikely to race the listener.

The reverse direction (vm-service's relationship to orchestrator) is explicitly nothing — vm-service has no business knowing the orchestrator exists.

### D9. Ollama unreachability is a typed error, not a crash

The orchestrator's voice-bridge code path calls Ollama via the OpenAI-compat endpoint. Slice 5 has to make sure that endpoint being unreachable (LAN partition, Ollama not running on the Mac Studio, model not loaded) returns a clean response from `/listen`, `/say`, and `/health`.

**Implementation shape:**
- `voice_bridge::interpret_*` returns `Result<Command, VoiceError>` where `VoiceError` already exists in `radiobox-voice`. Add an `OllamaUnreachable` variant if not present.
- HTTP handlers map `VoiceError::OllamaUnreachable` to HTTP 503 with `{ ok: false, error: { kind: "ollama_unreachable", message: "..." } }`.
- `/health` checks Ollama with a short-timeout HEAD or a no-op chat call (cached) and reports `{ ollama: { reachable: bool, last_check: ... } }`. The endpoint itself returns 200 even when Ollama is down — `/health` reports facts, it does not gate readiness on every dependency.

**Why:** TODO.md cross-cutting notes call this out explicitly: "Tests should tolerate Ollama being unreachable by returning a clear error at the orchestrator boundary — not by crashing." The orchestrator process surviving an Ollama outage is the explicit invariant.

**Alternative considered:** *Make `/health` 503 when Ollama is unreachable.* Tempting for symmetry with vm-service's `/health` (which 503s when the browser is down), but it conflates two questions: "is the orchestrator alive?" and "are its dependencies alive?" Slice-4 vm-service answers the first via 200 + a body that describes dependency state; we mirror that. Operators running `curl /health` see the body and decide.

### D10. CLI fallback — `RADIOBOX_ORCHESTRATOR_URL` env, sensible default

The CLI reads `RADIOBOX_ORCHESTRATOR_URL` (default `http://radiobox-vm.local:8080` or whatever the dev VM's mDNS name resolves to; documented in `deploy/satellite/README.md`). The default lives in `crates/radiobox-orchestrator/src/config.rs`.

**Why:** mDNS-based discovery is what the Pi already uses (`sshd, mDNS` line in DESIGN.md). The default should match what the operator's machine can resolve out of the box on the slice-5 dev VM; if mDNS is finicky, an IP override via env is the escape hatch.

**Alternative considered:** *Make the URL a required env (no default).* Annoying for the dev loop. Default-with-override is the right shape.

## Risks / Trade-offs

- **Risk: cross-compiling Rust to aarch64 from macOS is finicky.** The laptop is a MacBook (per CLAUDE.md). `cargo build --target=aarch64-unknown-linux-gnu` from macOS needs a linker — usually `cargo-zigbuild` or `cross`. → Mitigation: prefer `podman build --platform=linux/arm64` so the build runs entirely inside an ARM container on the laptop's QEMU emulator. Slow but reproducible. If QEMU emulation is too slow, fall back to `cross` with the `cross/aarch64-unknown-linux-gnu` image, which is what slice 4's build-and-push-chromium.sh likely already uses (verify during implementation; if so, copy that pattern verbatim).

- **Risk: `reqwest` with native-tls inflates the runtime image.** `libssl3` and its transitive deps push the runtime base from ~25MB to ~80MB and add a CVE-tracking surface. → Mitigation: target `rustls-tls` for `reqwest`. If a workspace dependency forces native-tls (audio decoding, etc.), feature-gate per-crate and accept the slightly bigger image. The value of `rustls` is also that it removes one moving part from the image; not blocking the slice on it.

- **Risk: `voice_bridge` running server-side breaks the existing `level4_e2e.rs` test.** That test exercises the full pipeline in-process; once the orchestrator is HTTP-fronted, the test either keeps the in-process shape (test-only) or switches to spawning a server. → Mitigation: keep the in-process shape — the underlying functions (`resolve::resolve`, `playback::play`, `voice_bridge::interpret_*`) are still callable as a library from tests. Add a sibling `level4_http_e2e.rs` that spawns a server and exercises the same fixtures over HTTP. The first asserts the pipeline; the second asserts the wire shape. Both run in CI.

- **Risk: laptop CLI loses offline functionality.** Once `radiobox` is an HTTP client, `radiobox say "play radio4"` fails when the VM is unreachable. → Mitigation: keep the `--local` flag on `voice-eval` (which is the only command that's actually useful offline — it just runs the model against a corpus). Other commands legitimately require a running orchestrator and that's the point.

- **Risk: VM ALSA quality is worse than laptop ALSA.** Dev validation of audio changes becomes harder to trust. → Mitigation: explicitly noted in `TODO.md` Slice 5; `DryRun` is the dev default; audio-quality work is slice 10. Operators wanting to hear a stream during dev still have `RADIOBOX_PLAYBACK_TARGET=local` available on the laptop CLI for one-off `mpv` runs against a URL the orchestrator returns (the response shape exposes the resolved URL when `now_playing` is queried).

- **Risk: MCP surface drift between this slice and slice 6/7.** Today the surface returns `now_playing` with a `source` URL; slice 7 wants URLs to never leave `bbc`. → Mitigation: document in this slice's specs that `now_playing.source` is transitional and will become an opaque content reference in slice 7. Test fixtures assert structure, not specific URL shapes, so the slice-7 swap is contained.

- **Trade-off: we ship two HTTP surfaces (MCP-ish + voice bridge) instead of one.** → Rationale: they answer different questions. `/mcp/tools/*` is the catalogue surface; `/listen` and `/say` are the integration glue. Folding them into one would mean turning `/listen` into a tool, but it's not a tool Gemma calls — it's a tool that *invokes* Gemma. Two surfaces is the right shape.

- **Trade-off: dev iteration on the orchestrator now requires a build-load-restart cycle on the VM** (`deploy/push-orchestrator.sh`) instead of `cargo run`. → Rationale: the same trade-off slice 4 made for vm-service. Dev iteration speed loses to topological accuracy. If it bites, we add a `cargo run` mode that hits a local laptop orchestrator on `127.0.0.1:8080` — but that's two configurations to maintain. Default to the VM-only path; revisit if pain.

## Migration Plan

1. **Schema centralisation.** Move tool schemas from `radiobox-voice/src/tools.rs` to `radiobox-common`. Update `radiobox-voice` to consume from there. Run `cargo test -p radiobox-voice` and confirm green.
2. **Axum HTTP surface.** Add the axum router + handlers for the six MCP tools, `/health`, `/mcp/tools`, `/listen`, `/say`, `/voice/warmup`. Wire shared state (config, reqwest client, optional cached voice-bridge handle). All handlers reuse the existing `resolve::resolve`, `playback::play`, `voice_bridge::*` paths.
3. **CLI as HTTP client.** Add `radiobox server` subcommand that starts the listener. Switch existing CLI subcommands to HTTP-client implementations using `RADIOBOX_ORCHESTRATOR_URL`. Keep `cargo test -p radiobox-orchestrator` green by spawning the server in tests.
4. **Containerfile + build/push.** Author the multi-stage `Containerfile`. Author `deploy/satellite/build-and-push-orchestrator.sh`. Build locally and confirm the image runs `radiobox server` correctly under `podman run --network=host -e RADIOBOX_PLAYBACK_TARGET=dry_run …`.
5. **Quadlet + provisioner.** Add `deploy/satellite/quadlets/radiobox-orchestrator.container`. Update `deploy/satellite/provision-guest.sh` to install it and to create `/etc/radiobox/orchestrator.env`. Update `deploy/satellite/verify.sh` with the three new probes.
6. **`deploy/push-orchestrator.sh`.** Author the wrapper. Smoke-test against the dev VM.
7. **End-to-end dev VM run.** Run `bash deploy/satellite/setup.sh`, then `bash deploy/satellite/verify.sh`. Run `radiobox play radio4` from the laptop with `RADIOBOX_ORCHESTRATOR_URL=http://<vm-ip>:8080` and confirm the `dry_run` target reports success (or `VmMpv` produces audio). Run `radiobox listen sounds/play-radio-4.wav` and confirm the same. Run a Tier 3 regression.
8. **Spec sync.** Archive the change after validation, merging the `orchestrator-packaging` (new), `mcp-tool-surface` (new), `playback` (modified), and `speech-understanding` (modified) deltas into `openspec/specs/`.

**Rollback:** Per-step. Steps 1–3 are in-process refactors that can be reverted with `git revert` and the laptop CLI returns to its pre-slice shape. Step 4 onwards adds new files but does not modify existing ones destructively, so reverts are safe. The dev VM can be recovered to its slice-4 state by removing `/etc/containers/systemd/radiobox-orchestrator.container` and `systemctl daemon-reload`. The orchestrator container's env file lives at `/etc/radiobox/orchestrator.env`; removing it and the Quadlet source returns the VM to slice-4 baseline. The laptop's `radiobox` binary in slice-5-shape will fail to start without a reachable orchestrator URL — that's the signal to either start the orchestrator container or `git revert` the CLI changes.

## Open Questions

- **Q1.** Does the workspace's `reqwest` already use `rustls-tls`, or does switching require breaking changes to `radiobox-voice` or other consumers? → Resolved during implementation by reading `Cargo.toml`. If broken, fall back to `debian:bookworm-slim` runtime + `libssl3`.
- **Q2.** Is the dev VM's mDNS name resolvable from the laptop out of the box, or do we need `.local` zeroconf wiring? → Resolved during implementation. If unreliable, document the IP-based override (`RADIOBOX_ORCHESTRATOR_URL=http://192.168.x.y:8080`) in the README.
- **Q3.** Should `radiobox status` aggregate the orchestrator's `/health` AND vm-service's `/health` for the operator, or keep them as separate queries? → Default to aggregated: `radiobox status` calls `GET /health` on the orchestrator, which internally calls vm-service `/health` and rolls up the answer. One HTTP call from the laptop.
- **Q4.** Where does the schema centralisation actually live — `radiobox-common` or a new `radiobox-tool-schemas` crate? → Default to `radiobox-common` for now; revisit if `common` starts feeling overloaded. The grouping is small enough that a dedicated crate is overkill.
- **Q5.** How does the CLI surface `Resolved via {tier}: {title}` and `Stream: {url}` when the pipeline runs server-side? → The orchestrator's tool-call response includes the resolved tier/title/URL fields (matching today's CLI output). The CLI prints them. No protocol invention — just put the existing `resolve::Resolved` shape into the JSON response.
