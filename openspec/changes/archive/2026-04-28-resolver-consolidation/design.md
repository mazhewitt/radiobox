## Context

After slice 5, the VM hosts four services: Gluetun (`bbc` netns owner), Chromium (joins `bbc` via Gluetun), vm-service Fastify (root netns, `Network=host`), and the orchestrator (root netns, `Network=host`). The orchestrator owns Tier 1 (RSS) and Tier 2 (MediaSelector HTTP); the vm-service owns Tier 3 (browser-driven). On-demand programmes today take a *two-hop* shape: orchestrator calls vm-service `/resolve/on-demand` to get a programme VPID, then orchestrator calls MediaSelector itself with that VPID to get the HLS URL. That second hop is what creates the BBC ID exclusives problem — the cookie that authorises the MediaSelector call lives in the browser session inside `bbc`, but the call is made by the orchestrator in root.

Slice 6's premise: collapse Tier 1, Tier 2, and Tier 3 ownership into one service ("the resolver") that lives entirely inside `bbc`. That service is what the existing vm-service becomes after gaining the RSS and MediaSelector clients (in TS, alongside the existing Playwright driver) and after being moved into Gluetun's netns. The orchestrator becomes a thin caller that posts a `content_ref` and receives a `Resolved` body. URLs still cross the netns boundary in this slice because the orchestrator still owns mpv; slice 7 retires that.

Stakeholders: solo dev project. Daily-driver invariant is `radiobox play radio4` and `radiobox play <on-demand>` continue to work end-to-end at the laptop CLI level. Operator-visible breakage is limited to the rename: `vm-service.service` → `radiobox-resolver.service`, `deploy/vm/deploy.sh` → `deploy/push-resolver.sh`. The orchestrator's MCP HTTP surface to external callers is byte-for-byte unchanged.

The constraint shaping this slice is the language boundary. The existing vm-service is Node/TypeScript with Playwright. Adding the Tier 1 RSS and Tier 2 MediaSelector clients in TS keeps the resolver one process, one language, one cookie jar — which is the point of the consolidation. Compiling the Rust `tier1_rss` and `tier2_api` modules into the resolver image as a sidecar binary would re-introduce a process boundary inside the same container and re-create the cookie-jar problem. The Rust modules are deleted; the TS equivalents are written from the same fixtures and asserted against the same golden URLs.

## Goals / Non-Goals

**Goals:**
- Single resolver service that owns Tier 1, Tier 2, and Tier 3 from one process inside `bbc`.
- Orchestrator ↔ resolver contract is a single endpoint: `POST /resolve { content_ref } → { tier, title, stream_url, ... }`.
- BBC ID exclusives resolve naturally: MediaSelector calls and the browser session share an in-process cookie jar.
- Operator-visible upgrade is a single `deploy/satellite/setup.sh` re-run; legacy vm-service unit and image are removed.
- The orchestrator has no Tier-specific code, no MediaSelector client, no RSS parser, no CDP code, and no BBC ID cookies.
- `deploy/push-resolver.sh` is the everyday command for resolver iteration (mirrors slice-5's `deploy/push-orchestrator.sh`).
- Tier 1 / Tier 2 / Tier 3 stream URLs are byte-for-byte identical to what slice-5 produces, asserted by golden tests in the resolver test suite.
- Slice-4 invariants hold: `bbc-storage-state.json` survives container restart and image upgrade; CDP recovery is in-process; Gluetun cycle restart cascades correctly.

**Non-Goals:**
- Resolver-owned playback. The orchestrator still holds mpv. Slice 7.
- Cross-netns IPC over a unix socket. The orchestrator still calls the resolver via LAN HTTP on `127.0.0.1:3000`. Slice 7.
- Removing `LocalMpv`/`VmMpv`. Slice 7.
- Hiding URLs from the orchestrator. URLs cross the boundary on the happy path because the orchestrator plays them. Slice 7.
- Adding a registry. Images continue to ship via `podman save | podman load`. Slice 10.
- Authentication on the resolver's HTTP surface. The port-map binds on `127.0.0.1` only; treating the host loopback as trusted is consistent with slice 4 and slice 5.
- A new MCP framework on the orchestrator side. The orchestrator's MCP envelope is unchanged.
- Implementing the standing `tier3-exclusives-via-session` change as its own thing. It is dissolved by this consolidation and archived as obsolete.
- Renaming the openspec capability `vm-service-packaging` to `resolver-packaging` retroactively in archived changes. The new capability is `resolver-packaging`; the old capability has its requirements removed and a stub remains for archive lineage.

## Decisions

### D1. Resolver is one process in TS; the Rust tier modules are deleted

The merged service is a single Node/TypeScript process that adds RSS and MediaSelector clients alongside the existing Playwright driver. The orchestrator's `tier1_rss.rs` and `tier2_api.rs` are deleted; their behaviour is re-implemented in TS (`resolver/src/tiers/tier1Rss.ts` and `resolver/src/tiers/tier2MediaSelector.ts`) using the same fixture corpus.

**Why:** The whole point of the consolidation is one process, one cookie jar, one language. Compiling the Rust modules into the resolver image as a sidecar process would re-introduce the boundary the slice is trying to dissolve. The TS rewrite is small (the RSS parsing is `<podcast>/<channel>/<item>/<enclosure>` shape against a known feed; MediaSelector is one HTTPS GET + JSON parse + URL pick). Both have small, well-known fixture corpora that move across to assert byte-equivalent output.

**Alternatives considered:**
- *Compile the Rust modules into a thin static binary and ship it inside the resolver image, called via child-process execution.* Re-creates the cookie-jar problem because cookies live in Node and the binary makes the MediaSelector call. Adds a build-time cross-compile chore. Rejected.
- *Compile the Rust modules into a Node N-API addon.* Heavy build complexity for ~200 lines of HTTP+parse logic. Rejected.
- *Keep the Rust clients in the orchestrator and have the orchestrator pass cookies to the MediaSelector call by forwarding them through a `/cookies/get` resolver endpoint.* This is exactly the cookie-handoff anti-pattern the slice is trying to eliminate. Rejected.

### D2. Resolver joins Gluetun's netns; Fastify port is exposed via Gluetun's existing port-map

The resolver Quadlet declares `Network=container:radiobox-gluetun`. Inside `bbc`, the resolver binds Fastify on `0.0.0.0:3000`. Gluetun's existing slice-4 port-map (`PublishPort=127.0.0.1:3000:3000`) makes that listener reachable from root loopback for the orchestrator to call.

**Why:** The slice-4 `network-isolation` capability already declared the `127.0.0.1:3000:3000` port-map "for any future bbc-resident service intending to publish a Fastify-equivalent listener back into root." Slice 6 is exactly that future. Two sub-decisions fall out:
- Containers joining via `--network=container:gluetun` cannot declare their own `PublishPort=`; only the netns owner (Gluetun) can. The slice-4 spec already pre-declared this port. We don't have to touch the Gluetun unit.
- The orchestrator's HTTP client URL stays `http://127.0.0.1:3000` from root loopback. Slice-5 orchestrator code does not need to change to find the new home.

**Alternatives considered:**
- *Run the resolver in root with `Network=host` like slice-5 vm-service.* Re-introduces the netns boundary between the Tier 2 MediaSelector call (now in root) and the browser session (still in `bbc`). Defeats the consolidation. Rejected.
- *Keep Fastify in root and only move the tier code into the bbc-side process.* That's the current shape minus the rename. Doesn't dissolve the cookie problem. Rejected.

### D3. Capability rename: `vm-service-packaging` → `resolver-packaging`, with the old capability's requirements removed

The new capability lives at `openspec/specs/resolver-packaging/` after archive. The old capability at `openspec/specs/vm-service-packaging/` has every requirement REMOVED in this slice's delta. The directory remains as a stub for archive lineage, but new requirements never accrue there.

**Why:** OpenSpec doesn't have a first-class "rename capability" operation; the operations available are ADD/MODIFY/REMOVE on requirements. The cleanest expression of "vm-service-packaging is gone, resolver-packaging is here, both describe the same physical artefact at different points in time" is two delta files: a NEW spec for `resolver-packaging`, and a REMOVED-everything delta for `vm-service-packaging` with each removal carrying a `Reason` and `Migration` line that points at the new home.

**Alternatives considered:**
- *Keep the capability name as `vm-service-packaging` and just modify all its requirements.* Misleading: the capability now describes a service named "resolver" living in `bbc`. The name is the contract; renaming it makes the spec readable. Rejected.
- *Archive the `vm-service-packaging` directory entirely.* OpenSpec archive workflow doesn't directly support capability deletion, only requirement-level removal. Pragmatic shape: REMOVE all requirements, the empty stub stays.

### D4. Orchestrator-side resolver client lives at `crates/radiobox-orchestrator/src/resolve.rs` (rewritten)

`resolve.rs` is rewritten end-to-end: the existing tier-orchestration logic (try Tier 2, fall back to Tier 3, etc.) is deleted; the new file is a ~50-line reqwest-based HTTP client that posts a `content_ref` and parses the `Resolved` body. The MCP handler functions in `crates/radiobox-orchestrator/src/http.rs` keep calling `resolve::resolve(...)` so the MCP envelope mapping doesn't change.

**Why:** Keeping the function name and call site stable means the slice-5 MCP handlers and contract tests don't need to know that the implementation moved. The function signature changes only in its return type — instead of producing a `ResolvedContent` from in-process tier code, it produces the same shape from a parsed HTTP response.

**Alternatives considered:**
- *Inline the HTTP call into each MCP handler.* Six handlers × six near-identical reqwest calls. Rejected.
- *Move the client into `radiobox-common` as a shared helper.* The orchestrator is the only consumer; common is for things crossing crate boundaries. Rejected.

### D5. Resolver client surfaces resolver typed errors directly into the MCP envelope

The orchestrator's `resolve::resolve` returns `Result<Resolved, ResolverError>` where `ResolverError` enumerates the resolver's documented `error.kind` values plus a `ResolverUnreachable` variant for connection-level failures. The MCP handlers map each kind 1:1 into the existing slice-5 envelope's `error.kind` enum, with a one-time addition of `resolver_unreachable`.

**Why:** Slice 5 already introduced `ollama_unreachable` and `vm_service_unreachable` as typed envelope errors. Adding `resolver_unreachable` (and aliases for the other resolver-side kinds) follows the same shape. The orchestrator does not invent error kinds — it forwards what the resolver said, plus a connection-level fallback. This makes the MCP envelope a faithful mirror of the resolver's contract, which simplifies tests.

**Open question:** should the orchestrator rename `vm_service_unreachable` to `resolver_unreachable`, or keep the legacy name for one slice's transition? See Q3 below.

### D6. The resolver's `/health` body is the canonical readiness shape; orchestrator `/health` aggregates it under `resolver.*`

Today, slice-5 orchestrator `/health` returns `{ orchestrator, ollama, vm_service }`. After this slice, the `vm_service` field is renamed to `resolver` and contains the resolver's full `/health` body (`vpn`, `browser`, `session`, `version`). The shape rename is an MCP-surface change that's part of slice 6's spec deltas.

**Why:** Renaming the field is honest: there is no vm-service anymore. Operators reading `radiobox status` see `resolver: ok` (or the relevant decomposition). Slice-7 already plans a similar shape change when the resolver gains `/play`; doing the field-name change now means slice 7 doesn't have to.

**Alternative considered:** *Keep the field name `vm_service` for one slice for backwards compatibility.* No external consumer depends on the field name (the laptop CLI is the only consumer and it's in this repo). YAGNI; rename now.

### D7. Test corpus moves; behaviour parity is asserted by lifting golden URLs across

The slice-1 Tier-2-DASH-manifest fixture (the deterministic URL `https://a.files.bbci.co.uk/.../bbc_radio_fourfm.mpd`) is asserted in `resolver/tests/tiers/tier2.test.ts` with the same expected output the existing `crates/radiobox-orchestrator/tests/level2_tier_clients.rs` asserts today. Tier 1 RSS golden parses (the news quiz, more or less) move similarly. The existing Rust tests are deleted in the same commit that creates the TS replacements.

**Why:** Without parity tests, the rewrite risks subtle URL drift (extra slashes, different escape rules, different default user-agent). The fixtures are small, the URLs are deterministic, and asserting bit-for-bit equality is the cheapest way to prove the rewrite preserves behaviour.

**Alternative considered:** *Keep the Rust tests as a separate crate that just calls the resolver via HTTP and asserts the URL it returns.* Doable, but it means CI runs the whole resolver container to test what was a 50-line pure function. Rejected.

### D8. Resolver Containerfile is a near-clone of slice-4's `vm-service/Containerfile`

The build is multi-stage Node + TS-compile + production-only `npm ci`. The runtime layer is `node:22-bookworm-slim` with `dist/` and `node_modules/` copied in. The differences from slice 4 are: the package name (`radiobox-resolver` instead of `radiobox-vm-service`), the new TS dependencies for RSS/MediaSelector, and the entrypoint script (unchanged in shape, renamed).

**Why:** Slice 4 already proved this Containerfile shape works for the Fastify/Playwright service. The merged service has the same runtime requirements (Node, no Chromium, mounts for storage state). Re-using the shape means the build/push helper is a near-clone too.

### D9. `deploy/vm/deploy.sh` is renamed `deploy/push-resolver.sh`

`deploy/vm/deploy.sh` is renamed `deploy/push-resolver.sh` in the same commit that introduces the resolver. The slice-2 `deploy/lib/remote.sh` continues to be the shared transport library; the renamed script sources it.

**Why:** The slice-5 design's "rule of three" note flagged that once we have three deploy commands (`deploy/vm/deploy.sh` for vm-service, `deploy/push-orchestrator.sh` for orchestrator, and a future slice-7 `deploy/push-resolver.sh`), we should consolidate. Slice 6 turns the second pair into the canonical name. We're not consolidating into a single dispatcher in this slice — that's still a future move — but matching the name pattern now makes the future consolidation a one-line change.

**Alternative considered:** *Keep `deploy/vm/deploy.sh` as a synonym for one slice.* Adds a no-op shim and confusion ("which one do I run?"). The cost of the rename is one README edit and one operator-side mental swap. Rejected.

### D10. Storage state migration is a no-op at the host path

The host path for `bbc-storage-state.json` (today: under `/var/lib/radiobox/` or wherever slice 4 writes it; check `provision-guest.sh` for canonical) is preserved across the rename. The new resolver Quadlet mounts the same host path under the same in-container path (`/app/bbc-storage-state.json`).

**Why:** Forcing a re-login on every operator at upgrade time would be needless friction. The file is opaque to the rename; only the unit that mounts it changes name. The provisioner's existing `write_if_different` / `mkdir -p` shape handles the case where the file is already present.

**Open question:** does the slice-4 host path need to move to `/var/lib/radiobox/resolver/` for naming consistency? See Q4.

### D11. Tier-3 health gate moves from "orchestrator pre-flights vm-service /health" to "resolver returns typed errors"

Slice 5's content-resolution capability requires the orchestrator to call vm-service `/health` before delegating Tier 3 work. That round-trip is removed. The resolver's `/resolve` handler does the vpn/browser readiness check internally and returns HTTP 503 with `error.kind: "vpn_unavailable"` or `"browser_unavailable"`. The orchestrator maps those to MCP envelope errors.

**Why:** The pre-flight made sense when the orchestrator was the dispatcher between two services; now there's only one. A separate `/health` round-trip per resolve doubles the orchestrator-resolver round-trip count for no information gain — the resolver always checks readiness internally before doing the work, so the pre-flight is duplicate.

**Caveat:** the `browser-control` capability still exposes `/health` for operator-facing diagnostics (`radiobox status`, the verifier's reachability probe). It just isn't the orchestrator's dispatch precondition.

## Risks / Trade-offs

- **Risk: the TS rewrite of Tier 1/2 introduces a subtle URL-construction bug** that the Rust tests would have caught but the TS tests don't. → Mitigation: lift the exact golden URLs from the existing Rust tests into the TS test corpus. Add a `manifestHash` golden where applicable. Treat any URL change as a test failure, not an "improvement".

- **Risk: BBC ID session-expiry handling regresses** when the MediaSelector call path moves to the resolver. The current orchestrator code has retry logic that handles `selectionunavailable` by re-issuing the call after a session refresh; the TS port has to preserve that. → Mitigation: explicit retry test in the resolver test suite using a recorded `selectionunavailable` response, asserting the resolver triggers a session refresh before re-issuing.

- **Risk: resolver Containerfile inflates beyond the slice-4 ~120MB target** because of new TS dependencies (xml parser, etc.). → Mitigation: prefer built-in Node features where possible (the global `fetch` for HTTPS); if `fast-xml-parser` is needed, it's <100KB. If image grows past 200MB, audit dependencies.

- **Risk: Gluetun cycle behaviour with three netns-joined containers (Gluetun, Chromium, resolver) hasn't been exercised.** Slice 3 only had Gluetun + Chromium; slice 4 didn't add a third. → Mitigation: extend the slice-3/4 ten-cycles test to assert all three containers reach a healthy state. Add it to `deploy/satellite/tests/`. The `BindsTo=`/`PartOf=` semantics are documented but the third container is new; verify before declaring done.

- **Risk: orchestrator-resolver HTTP loops without idempotency could cascade on a transient resolver error** (e.g. orchestrator retries `play_live_radio`, resolver double-charges Tier 2 attempts). → Mitigation: the orchestrator's `play_*` MCP handlers do not currently retry — they surface errors. Don't add retry logic in this slice. If the user triggers a retry, the MCP handler treats it as a fresh request. The resolver itself is responsible for tier fallback; no orchestrator-side retry loop is introduced.

- **Risk: removing `radiobox-vm-service.{container,service}` from a guest mid-upgrade could leave the orchestrator unable to resolve Tier 3 requests during the window between unit-removal and resolver-unit-start.** → Mitigation: provisioner ordering is "install resolver first, verify, then remove legacy." If the resolver fails to come up, the legacy is still there to roll back to. Document this in the migration plan section.

- **Risk: storage-state file mount permissions** could break across the rename if the new Quadlet runs as a different user than the old. → Mitigation: the new Quadlet runs as the same UID/GID as the old (no user change in this slice). Spot-check `podman inspect --format '{{.Config.User}}'` against the slice-4 container before declaring done.

- **Trade-off: Rust → TS rewrite costs developer time but is the only way to get the cookie-jar consolidation.** → Rationale: ~200 lines of code across two modules, with deterministic golden tests. The cost is one afternoon, the benefit is the structural payoff that makes slice 7 cheap.

- **Trade-off: orchestrator MCP envelope error kinds grow** (`resolver_unreachable` joins `ollama_unreachable`/`vm_service_unreachable`, and `vm_service_unreachable` is renamed to `resolver_unreachable` per D6). → Rationale: keeping legacy names creates documentation rot. One-time rename in the same slice that changes the field name in `/health`. Pre-production project, no external consumers — the cost is low.

## Migration Plan

1. **Create `resolver/` from `vm-service/`.** `git mv vm-service resolver`. Update package.json `name` to `radiobox-resolver`. Update `vitest.config.ts` paths if they're absolute. Run `cd resolver && npm install && npm run build && npm test` from the laptop and confirm the existing test suite passes against the renamed tree.
2. **Add Tier 1/2 client modules to `resolver/src/tiers/`.** Implement `tier1Rss.ts` and `tier2MediaSelector.ts` mirroring the Rust logic. Cover with unit tests using the lifted golden URLs (slice-1 DASH manifest, the existing `level2_tier_clients.rs` fixtures).
3. **Add `POST /resolve` to `resolver/src/index.ts` (or a new `resolveRoute.ts`).** Wire it to the new tier modules + the existing browser-driven Tier 3 helper. Cover happy path and error paths in `resolver/tests/`.
4. **Add `/health` extensions if needed.** The new `/health` body should include `vpn`, `browser`, `session`, and `version` — review against today's `vm-service/src/health.ts` and `vpn.ts` for parity.
5. **Author `resolver/Containerfile`.** Near-clone of `vm-service/Containerfile` from slice 4. Build locally with `podman build --platform=linux/arm64`. Run the container with `--network=host` (test mode) and confirm the test suite passes against the running container.
6. **Author `deploy/satellite/build-and-push-resolver.sh`.** Near-clone of `build-and-push-vm-service.sh`. Tag scheme `localhost/radiobox-resolver:debian-trixie-<YYYYMMDD>`. Run against the dev VM and confirm the image lands on the guest.
7. **Author `deploy/satellite/quadlets/radiobox-resolver.container`.** Set `Network=container:radiobox-gluetun`, `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `EnvironmentFile=/etc/radiobox/resolver.env`. Storage-state mount preserved from slice 4.
8. **Update `deploy/satellite/provision-guest.sh`.** Install the resolver Quadlet *before* removing the legacy vm-service Quadlet. Sequence: install resolver → daemon-reload → enable+start resolver → verify resolver `/health` reachable → stop legacy vm-service → remove legacy unit → daemon-reload. Roll back to legacy if resolver `/health` fails.
9. **Rename `deploy/vm/deploy.sh` → `deploy/push-resolver.sh`.** Update README references. Update `TODO.md` Slice 6 status.
10. **Delete orchestrator tier code.** Remove `crates/radiobox-orchestrator/src/{tier1_rss,tier2_api,tier3_browser}.rs`. Rewrite `resolve.rs` as the HTTP client. Delete `crates/radiobox-orchestrator/tests/{level1_browser_mediaselector,level2_tier_clients}.rs` (their behaviour is now covered by `resolver/tests/`). Update `crates/radiobox-orchestrator/Cargo.toml` to drop now-unused deps (XML parser etc.).
11. **Update orchestrator MCP `/health` field rename.** `vm_service` → `resolver`. Update `mcp-tool-surface` capability via a follow-on doc note (the field rename is a captured spec change in this slice's `content-resolution` delta — see the ADDED `Orchestrator delegates all content resolution` requirement). Update the laptop CLI `Status` command to print `resolver: ...` instead of `vm-service: ...`.
12. **Update `deploy/satellite/verify.sh`.** Swap vm-service probes for resolver probes. Add the smoke `POST /resolve { kind: "live_radio", name: "radio4" }` probe.
13. **Live validation on the dev VM.** Run `bash deploy/satellite/build-and-push-resolver.sh`, `bash deploy/satellite/setup.sh`, `bash deploy/satellite/verify.sh`. From the laptop, run `radiobox play radio4`, `radiobox play <a podcast>`, `radiobox play "Desert Island Discs"`, and `radiobox play <a BBC Sounds exclusive>` — confirm each resolves end-to-end with the same stream URL the slice-5 path produced.
14. **Archive obsolete change.** `openspec archive tier3-exclusives-via-session` (or whatever the change name is) with the reason "obsolete after resolver consolidation". Mention in `TODO.md`.
15. **Spec sync.** After the change is merged and validated, run the archive workflow to merge `resolver-packaging` (new), `content-resolution-service` (new), `vm-service-packaging` (removed-everything), `content-resolution` (modified), `browser-control` (modified), `network-isolation` (modified) into `openspec/specs/`.

**Rollback:** Per-step. Steps 1–6 are local-only refactors that can be reverted with `git revert` and don't touch the dev VM. Step 7 onward modifies the dev VM but the provisioner installs the resolver before removing the legacy vm-service, so a failed resolver bring-up leaves the legacy intact and the operator can roll back by `git revert` and re-running the provisioner. The legacy vm-service image and Quadlet are not deleted from disk during a failed bring-up; only after the resolver passes its smoke probe.

## Open Questions

- **Q1.** Does the existing `vm-service/Containerfile` use a static UID/GID for the runtime user? If so, we preserve it byte-for-byte in the resolver Containerfile to keep `bbc-storage-state.json` permission compatibility. → Resolved during implementation by reading the existing Containerfile.
- **Q2.** Does `radiobox listen sounds/play-radio-4.wav` need any change beyond the field rename? → Default no; the voice bridge already produces a tool call that lands in the orchestrator's MCP handler, which calls the resolver client. The wire shape stays the same.
- **Q3.** Should the orchestrator rename its envelope error kind `vm_service_unreachable` → `resolver_unreachable` in this slice, or keep the legacy name for one slice? → Default rename in this slice. There's no external consumer and renaming later is more churn (two breaking changes instead of one).
- **Q4.** Should the host path for `bbc-storage-state.json` move to `/var/lib/radiobox/resolver/` for naming consistency? → Default no. Moving it forces a session re-login. The path name is internal; the rename can land in slice 10 alongside Pi bring-up if it ever matters.
- **Q5.** Does any test currently rely on the orchestrator's `tier3_browser::check_vm_health` to assert health-gating behaviour? → Resolved during implementation by `git grep`. If yes, those tests move to the resolver's test suite (as resolver-side health probes); if no, they're deleted with the function.
- **Q6.** Is the slice-1 deterministic DASH manifest URL the only Tier 2 URL shape, or are there per-station variants? → Resolved during implementation by reading `tier2_api.rs` and lifting *every* fixture URL into the TS test corpus.
