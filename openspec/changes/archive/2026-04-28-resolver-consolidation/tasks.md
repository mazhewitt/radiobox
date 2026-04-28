## 1. Rename `vm-service/` to `resolver/` (laptop)

- [x] 1.1 `git mv vm-service resolver`. Resolve any path-sensitive imports inside `resolver/src/`. Confirm `resolver/` builds with `cd resolver && npm install && npm run build`.
- [x] 1.2 Update `resolver/package.json` `name` to `radiobox-resolver`. Update any `description`/`bin` references that say "vm-service".
- [x] 1.3 Update `resolver/.dockerignore`, `resolver/.env.example`, `resolver/tsconfig.json` for any path/name strings carrying `vm-service` or `vm_service`.
- [x] 1.4 Run `cd resolver && npm test` and confirm the existing slice-3/4 test suite passes against the renamed tree (no behaviour changes yet).
- [x] 1.5 `git grep -n 'vm-service\\|vm_service\\|VM_SERVICE\\|VmService\\|vmService'` across the whole repo and update remaining references (READMEs, code comments, env-var aliases) to `resolver`/`RESOLVER`/`Resolver`. Carve out exceptions for archived openspec changes — don't rewrite history.

## 2. Tier 1 RSS client in TS (laptop)

- [x] 2.1 Add `resolver/src/tiers/tier1Rss.ts` exporting `resolvePodcast(programmeId: string, label: string): Promise<Resolved>`. Behaviour mirrors `crates/radiobox-orchestrator/src/tier1_rss.rs`: GET the podcast's RSS feed, parse, return the latest enclosure URL with title/programme_id.
- [x] 2.2 Pick an XML parser (`fast-xml-parser` preferred for size/speed; verify it handles BBC's RSS shape against a recorded fixture). Add to `resolver/package.json`.
- [x] 2.3 Add `resolver/tests/tiers/tier1Rss.test.ts`. Lift the golden RSS fixtures used by `tier1_rss.rs` test cases (or record fresh ones from the live feed) and assert the parsed enclosure URL byte-for-byte against the Rust test's expected value.
- [x] 2.4 Cover the unknown-podcast branch (returns a typed error with `kind: "unknown_entity"`).
- [x] 2.5 Cover the upstream-bad branch (RSS fetch returns 5xx → typed error with `kind: "upstream_bad"`).

## 3. Tier 2 MediaSelector + DASH manifest client in TS (laptop)

- [x] 3.1 Add `resolver/src/tiers/tier2MediaSelector.ts` exporting `resolveOnDemand(vpid: string, label: string): Promise<Resolved>` and `resolveLiveRadio(stationId: string, label: string): Promise<Resolved>`. Behaviour mirrors `crates/radiobox-orchestrator/src/tier2_api.rs`.
- [x] 3.2 The live-radio path uses the slice-1 deterministic DASH manifest URL: `https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/{stationId}.mpd`. Implement and unit-test against the slice-1 fixture URL byte-for-byte.
- [x] 3.3 The on-demand path GETs `https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/apple-ipad-hls/vpid/{vpid}` (preserving the slice-3/4 path), parses JSON, picks the first playable HLS variant, returns `{ tier: "tier3", title, stream_url }`.
- [x] 3.4 Use the in-process cookie jar (Playwright's `request` context, or share the browser context's `requestContext()`) so MediaSelector calls inherit BBC ID session cookies for exclusives.
- [x] 3.5 Add `resolver/tests/tiers/tier2MediaSelector.test.ts`. Lift fixtures from `crates/radiobox-orchestrator/tests/level2_tier_clients.rs` and assert byte-equivalent output. Add an exclusives-path fixture asserting the Cookie header is present on the MediaSelector request.
- [x] 3.6 Add a recorded `selectionunavailable` fixture and assert the resolver retries after a session refresh before failing (preserves slice-3 retry semantics).

## 4. Resolver `POST /resolve` route (laptop)

- [x] 4.1 Add `resolver/src/resolveRoute.ts` (or fold into `resolver/src/index.ts`) registering `POST /resolve`. Validate the JSON body shape (`{ kind: "live_radio"|"podcast"|"on_demand", name: string }`); 400 on validation failure with `error.kind: "validation"`.
- [x] 4.2 Implement tier orchestration: for `live_radio`, try Tier 2 first (deterministic URL), fall back to Tier 3 (browser-driven station resolution + MediaSelector); for `podcast`, try Tier 1 (RSS), fall back to Tier 3; for `on_demand`, run Tier 3 metadata lookup followed by Tier 2 MediaSelector. Match the existing `crates/radiobox-orchestrator/src/resolve.rs` semantics.
- [x] 4.3 VPN/browser pre-flight is internal: cache a 10-second geo-IP probe; if not `GB`, return 503 `vpn_unavailable`; if Tier 3 needed and CDP unreachable, return 503 `browser_unavailable`.
- [x] 4.4 Build the `Resolved` response shape: `{ tier, title, stream_url, programme_id?, vpid?, expires_at? }`. Map tier names to `tier1|tier2|tier3` exactly.
- [x] 4.5 Build the error response shape: `{ error: { kind, message, tried? } }`. `tried` is populated for `tier_exhausted` only.
- [x] 4.6 Add `resolver/tests/resolve.test.ts` covering each kind's happy path, the validation branch, the tier_exhausted branch (with a `tried` array), and the vpn_unavailable branch (using a stubbed geo-IP probe).
- [x] 4.7 Add a tests-helpers utility in `resolver/tests/` that boots the Fastify server in-process on a random port for end-to-end test cases (mirrors slice-5 orchestrator contract-test helper).

## 5. Resolver `/health` shape extension (laptop)

- [x] 5.1 Update `resolver/src/health.ts` (or the inlined handler) to return `{ resolver: { running: true, version }, vpn: { connected, detected_country, last_check }, browser: { running, reason }, session: { authenticated, email } }`.
- [x] 5.2 The endpoint MUST return HTTP 200 even when subsystems are down (the body describes state). Existing slice-3/4 invariants for VPN/browser-down behaviour remain.
- [x] 5.3 Add `resolver/tests/health.test.ts` asserting all-up shape, vpn-down shape, browser-down shape, session-unauthenticated shape.

## 6. Resolver Containerfile + image build/push (laptop, satellite)

- [x] 6.1 Author `resolver/Containerfile`. Multi-stage Node build: builder stage compiles TS, runtime stage `node:22-bookworm-slim` with `dist/`, production `node_modules/`, and any runtime config files. ENTRYPOINT runs the resolver. EXPOSE 3000.
- [x] 6.2 Confirm the image does not contain Chromium, Rust toolchain, or test fixtures (compare layer sizes against slice-4 vm-service image).
- [x] 6.3 Author `deploy/satellite/build-and-push-resolver.sh`, near-clone of `build-and-push-vm-service.sh`. Tag scheme `localhost/radiobox-resolver:debian-trixie-<YYYYMMDD>`. `podman build --platform=linux/arm64`, `podman save | ssh ... podman load`. Idempotent skip on existing local tag.
- [x] 6.4 Smoke-test build locally: `bash deploy/satellite/build-and-push-resolver.sh` from the laptop against the dev VM. Confirm `podman image exists localhost/radiobox-resolver:<tag>` returns 0 on the guest.

## 7. Resolver Quadlet `.container` file (satellite)

- [x] 7.1 Author `deploy/satellite/quadlets/radiobox-resolver.container`. `[Unit]`: `Description=Radiobox unified resolver (Tier 1/2/3)`, `After=radiobox-gluetun.service`, `Wants=radiobox-gluetun.service`, `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`. `[Container]`: `Image=localhost/radiobox-resolver:__RESOLVER_IMAGE_TAG__`, `Network=container:radiobox-gluetun`, `EnvironmentFile=/etc/radiobox/resolver.env`, `Volume=/var/lib/radiobox/bbc-storage-state.json:/app/bbc-storage-state.json` (or whatever the slice-4 host path is — confirm via `provision-guest.sh`), `ContainerName=radiobox-resolver`. `[Service]`: `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. `[Install]`: `WantedBy=multi-user.target`.
- [x] 7.2 Add a leading comment block naming the source-of-truth (this repo path), the `__RESOLVER_IMAGE_TAG__` placeholder substituted at install time, and the canonical generated unit name (`radiobox-resolver.service`).
- [x] 7.3 Confirm the `Restart=`/`StartLimitBurst=` values match slice-4 conventions for vm-service so cascading-failure semantics across the four units (Gluetun, Chromium, resolver, orchestrator) are uniform.

## 8. Provisioner — install resolver, remove legacy vm-service (satellite)

- [x] 8.1 Edit `deploy/satellite/provision-guest.sh` to install `radiobox-resolver.container` before removing the legacy vm-service unit. Order: install resolver Quadlet → write `/etc/radiobox/resolver.env` (template from existing vm-service env, renamed) → daemon-reload → enable+start resolver → wait for `/health` reachable on root loopback → only then stop+disable+remove legacy `radiobox-vm-service.{container,service}` and remove the legacy image (`podman image rm localhost/radiobox-vm-service:*`).
- [x] 8.2 Roll back behaviour: if the resolver fails its post-install `/health` probe within a bounded timeout, abort and leave the legacy vm-service running. Document in the script comment block.
- [x] 8.3 Update `provision-guest.sh` to NOT install `radiobox-vm-service.container` on a fresh provision. Existing slice-4 quadlet under `deploy/satellite/quadlets/` is deleted from the repo in this same change.
- [x] 8.4 Emit slice-2/3-style structured log markers (`→ writing radiobox-resolver.container`, `✓ skipped (radiobox-resolver.container already current)`, `→ created /etc/radiobox/resolver.env`, `→ removing legacy radiobox-vm-service.container`) for every step.
- [x] 8.5 Re-run `deploy/satellite/tests/idempotency.sh`; confirm second run reports only `✓ skipped` for the resolver and reports nothing about the (already-removed) legacy vm-service.

## 9. Verifier probes — resolver presence, reachability, `/resolve` smoke (satellite)

- [x] 9.1 In `deploy/satellite/verify.sh`, add a probe asserting `/etc/containers/systemd/radiobox-resolver.container` exists and contains the expected substituted image tag.
- [x] 9.2 Add a probe asserting `systemctl cat radiobox-resolver.service` references a Quadlet generator path.
- [x] 9.3 Add a probe asserting `systemctl is-active radiobox-resolver.service` returns `active`.
- [x] 9.4 Add a probe asserting `curl -sf http://127.0.0.1:3000/health` from the guest's root netns returns HTTP 200 with the documented shape (`resolver.running: true`, `vpn.connected` and `browser.running` present and bool-typed).
- [x] 9.5 Add an end-to-end smoke probe: `curl -sf -X POST http://127.0.0.1:3000/resolve -H 'content-type: application/json' -d '{"kind":"live_radio","name":"radio4"}'` returns HTTP 200 with `tier: "tier2"` and a non-empty `stream_url` matching the slice-1 deterministic DASH manifest pattern.
- [x] 9.6 Add a probe asserting `/etc/containers/systemd/radiobox-vm-service.container` does NOT exist and `systemctl cat radiobox-vm-service.service` returns "no such unit".
- [x] 9.7 Update verify.sh failure messages to point at `journalctl -u radiobox-resolver.service -n 50` and `podman logs radiobox-resolver` for resolver-side failures.

## 10. `deploy/push-resolver.sh` — dev-loop helper (laptop)

- [x] 10.1 Rename `deploy/vm/deploy.sh` → `deploy/push-resolver.sh`. Update its internal references from `vm-service` to `resolver`, including the unit name (`radiobox-resolver.service`) and the build-and-push helper name (`build-and-push-resolver.sh`).
- [x] 10.2 Confirm `deploy/push-resolver.sh` sources `deploy/lib/remote.sh` (slice-2 helper) and uses the same env-var contract as `deploy/push-orchestrator.sh` (`VM_SSH` etc.).
- [x] 10.3 Add a bounded `/health`-poll after restart, mirroring `deploy/push-orchestrator.sh`.
- [x] 10.4 Smoke-test: change `resolver/src/index.ts` (e.g. add a no-op log line), run `bash deploy/push-resolver.sh`, confirm the new image is built, loaded, and the restarted resolver surfaces the change in `/health` (commit SHA or build timestamp).
- [x] 10.5 Update `deploy/satellite/README.md` to document the rename and the new daily-driver command.

## 11. Orchestrator-side resolver client (laptop)

- [x] 11.1 Delete `crates/radiobox-orchestrator/src/tier1_rss.rs`, `tier2_api.rs`, `tier3_browser.rs`. Update `lib.rs`/`main.rs` to drop the `pub mod` declarations.
- [x] 11.2 Rewrite `crates/radiobox-orchestrator/src/resolve.rs`. New shape: `pub async fn resolve(cfg: &Config, content_type: ContentType, name: &str) -> Result<ResolvedContent, ResolverError>` posts a `content_ref` to `${RESOLVER_URL}/resolve`, parses the response, returns a `ResolvedContent` (existing type from `radiobox-common`).
- [x] 11.3 Add a `ResolverError` enum to `radiobox-common` (or `radiobox-orchestrator/src/resolve.rs`) covering `unknown_entity`, `tier_exhausted`, `vpn_unavailable`, `browser_unavailable`, `upstream_bad`, `validation`, and `resolver_unreachable`. Each variant carries the relevant message + (for tier_exhausted) the tried-list.
- [x] 11.4 Update `crates/radiobox-orchestrator/src/http.rs` MCP handlers to map `ResolverError` variants into the existing slice-5 envelope's `error.kind` enum. Add the new envelope kind `resolver_unreachable` (HTTP 503) and rename `vm_service_unreachable` → `resolver_unreachable` per design D6.
- [x] 11.5 Update orchestrator `Config::from_env` to read `RESOLVER_URL` (default `http://127.0.0.1:3000`). Add a `RADIOBOX_RESOLVER_URL` alias if helpful for explicit override; keep `VM_SERVICE_URL` accepted as a deprecated alias for one slice (logged as deprecated when used).
- [x] 11.6 Update `crates/radiobox-orchestrator/Cargo.toml` to drop dependencies that were only used by the deleted tier modules (XML parser, etc.). Run `cargo build --release` and confirm green.

## 12. Orchestrator MCP `/health` field rename (laptop)

- [x] 12.1 In `crates/radiobox-orchestrator/src/http.rs` `/health` handler, rename the `vm_service` field to `resolver`. The body shape is otherwise unchanged.
- [x] 12.2 The reachability check inside that handler now calls the resolver `/health` endpoint and forwards its body verbatim into the `resolver.*` field of the orchestrator `/health` response.
- [x] 12.3 Update `radiobox status` CLI subcommand to print `resolver: <reachable|unreachable>` instead of `vm-service: <...>`.
- [x] 12.4 Update the slice-5 MCP contract test (`crates/radiobox-orchestrator/tests/mcp_contract.rs`) to assert the renamed field. Run `cargo test -p radiobox-orchestrator --test mcp_contract` and confirm green.

## 13. Orchestrator-side contract test for the resolver client (laptop)

- [x] 13.1 Add `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs`. Helper that spawns a stub HTTP server pretending to be the resolver, listens on a random port, and answers `POST /resolve` with canned bodies for each `(kind, name)` pair the orchestrator's MCP handlers can issue.
- [x] 13.2 Per-tool tests asserting that for each MCP tool (`play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing`), the orchestrator's outbound `POST /resolve` body matches the documented `content_ref` shape and the inbound `Resolved` body is correctly mapped into the MCP envelope.
- [x] 13.3 Error-path tests: stub the resolver to return each of `unknown_entity` (404), `tier_exhausted` (422), `vpn_unavailable` (503), `browser_unavailable` (503), `upstream_bad` (502), `validation` (400). Assert the orchestrator MCP envelope's `error.kind` matches the resolver's kind verbatim and the HTTP status follows the slice-5 mapping table.
- [x] 13.4 Connection-level test: spawn no resolver, point `RESOLVER_URL` at a closed port, call an MCP tool, assert the envelope has `error.kind: "resolver_unreachable"` and HTTP 503.
- [x] 13.5 Run `cargo test -p radiobox-orchestrator --test mcp_resolver_contract` and confirm green.

## 14. Existing pipeline regression — `level4_e2e.rs` and `level4_http_e2e.rs` (laptop)

- [x] 14.1 Update `crates/radiobox-orchestrator/tests/level4_e2e.rs` (and the slice-5 `level4_http_e2e.rs`) so they spin up a stub resolver alongside the stub Ollama. The tests' assertions about `(tool, entity)` and URL-present invariants should be unchanged in semantics; only the source of the URL changes from in-process tier code to a stubbed resolver response.
- [x] 14.2 Delete `crates/radiobox-orchestrator/tests/level1_browser_mediaselector.rs` and `crates/radiobox-orchestrator/tests/level2_tier_clients.rs`. Their behaviour is now covered by `resolver/tests/`.
- [x] 14.3 Run `cargo test -p radiobox-orchestrator` and confirm all remaining test files are green.

## 15. Live validation on the dev VM (vm)

- [x] 15.1 From the laptop, run `bash deploy/satellite/build-and-push-resolver.sh` and capture logs. Confirm the image is on the guest.
- [x] 15.2 Run `bash deploy/satellite/setup.sh` against the dev VM. Confirm the resolver Quadlet install lines appear, `/etc/radiobox/resolver.env` is created, and the legacy vm-service Quadlet/image are removed.
- [x] 15.3 Run `bash deploy/satellite/verify.sh`. All probes (slice-2/3/4/5 plus the new resolver probes from §9) pass.
- [x] 15.4 From the laptop with `RADIOBOX_ORCHESTRATOR_URL=http://<vm-ip>:8080`, run `radiobox status`. Expect `orchestrator: ok`, `ollama: <reachable|unreachable>`, `resolver: reachable` (the renamed field).
- [x] 15.5 Run `radiobox play radio4` from the laptop. Confirm the orchestrator's `dry_run` target reports success and the response includes the resolved DASH manifest URL — byte-for-byte the same URL slice 5 produced.
- [x] 15.6 Run `radiobox play <a known podcast>` and confirm Tier 1 path returns the same enclosure URL the slice-5 pipeline would have produced.
- [x] 15.7 Run `radiobox play "Desert Island Discs"` (or a non-exclusive on-demand programme). Confirm Tier 3 → Tier 2 chained resolution returns a working HLS URL.
- [x] 15.8 Run `radiobox play <a BBC Sounds exclusive>` (a programme that requires BBC ID auth). Confirm the in-process cookie-jar handling works and the response is a playable URL — this is the Done-when criterion from `TODO.md` Slice 6.
- [x] 15.9 Manually simulate Gluetun being down: `sudo systemctl stop radiobox-gluetun.service`. Run `radiobox play radio4`. Confirm the orchestrator MCP envelope has `error.kind: "resolver_unreachable"` (resolver is BindsTo'd to Gluetun, so it stops with it). Restart Gluetun and confirm the resolver comes back up within 30s without orchestrator restart.
- [x] 15.10 Manually simulate browser being down: `sudo systemctl stop radiobox-bbc-chromium.service` while the resolver stays up. Run `radiobox play "Desert Island Discs"`. Confirm the envelope has `error.kind: "browser_unavailable"`. Restart the browser and confirm Tier 3 recovers without resolver restart (slice-4 in-process CDP recovery still applies).
- [x] 15.11 Manually exercise `deploy/push-resolver.sh` with a deliberate code change. Confirm the change is visible in the resolver's `/health` body after the push.

## 16. Archive obsolete `tier3-exclusives-via-session` change (laptop)

- [x] 16.1 Locate the standing change for `tier3-exclusives-via-session` (search `openspec/changes/` and `openspec/changes/archive/`). If active, archive it via `openspec archive <change-id>` (or document why the archive workflow doesn't apply if it never reached the proposal stage).
- [x] 16.2 Add a one-paragraph note to the archived change's `proposal.md` (or its archived directory's README) explaining that the consolidation in slice 6 dissolved the cookie-handoff problem, making the standing change obsolete.

## 17. Documentation (laptop)

- [x] 17.1 Update `deploy/satellite/README.md`: rename "vm-service" to "resolver" throughout; document `deploy/push-resolver.sh` as the dev-loop command; document the new `/etc/radiobox/resolver.env` env-file path.
- [x] 17.2 Update `TODO.md` Current Progress: mark slice 6 in progress / done after validation. Adjust the slice-6 description to reflect the actual landed shape (notably: TS rewrite of Tier 1/2; field rename in orchestrator `/health`; legacy vm-service unit/image removed by provisioner).
- [x] 17.3 Update `DESIGN.md` Current state: replace any remaining "vm-service" references with "resolver"; note that Tier 1/2/3 are now resolver-internal; strike the "tier3-exclusives via cross-service cookie handoff" gap.
- [x] 17.4 Update `CLAUDE.md` repository layout note: `vm-service/` → `resolver/`.

## 18. Spec sync

- [ ] 18.1 After the change is merged and validated, run the archive workflow to merge the `resolver-packaging` (new), `content-resolution-service` (new), `vm-service-packaging` (removed-everything), `content-resolution` (modified), `browser-control` (modified), `network-isolation` (modified) deltas into `openspec/specs/`.
