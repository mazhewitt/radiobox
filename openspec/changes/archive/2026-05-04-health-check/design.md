## Context

Radiobox now has two different operational-check shapes:

- `deploy/satellite/verify.sh` is the deep verifier. It checks provisioning assumptions, network isolation, fixture round-trips, audio passthrough, and service reachability.
- Day-to-day runtime debugging is still ad hoc: `systemctl`, `curl`, and journal inspection against orchestrator, resolver, Piper, and wakeword.

That split is workable while the service graph is small, but the current Phase 3 VM already has enough always-on services that operators need a faster runtime answer. The target state in `DESIGN.md` makes this more important, not less: the final Pi shape keeps the same root-netns plus `bbc`-netns split, the same resolver VPN/browser dependencies for Tier 2 and Tier 3, and the same wakeword/TTS/orchestrator services on the device.

Existing health surfaces are uneven:

- resolver already reports structured VPN, browser, and session state via `resolver/src/health.ts`
- orchestrator already reports process/dependency reachability via `crates/radiobox-orchestrator/src/server.rs`
- Piper already reports local readiness via `tts/src/main.rs`
- wakeword currently exposes no machine-readable health surface; `deploy/satellite/verify.sh` infers readiness from device probes and fixture runs

The design therefore has two parts: a fast runtime health-check tool and the missing service-local indicators it consumes.

## Goals / Non-Goals

**Goals:**

- Add a fast operator-facing health-check command for deployed targets.
- Keep the check non-mutating and fast enough for routine use.
- Reuse existing loopback health endpoints where possible.
- Add a wakeword-local health surface so the checker can rely on structured state instead of verifier-only heuristics.
- Distinguish `healthy`, `degraded`, and `failed` so Tier 1 usability can be separated from Tier 2/3 breakage.
- Keep the contract VM-first now while remaining portable to the future Pi target.

**Non-Goals:**

- Replacing `deploy/satellite/verify.sh`.
- Re-running fixture round-trips, playback smoke tests, or VPN mutation as part of the fast check.
- Adding a new external dependency for the wakeword service.
- Folding every service into one orchestrator-owned `/health` payload in this change.
- Adding Pi deployment automation before Pi hardware exists.

## Decisions

### 1. Keep runtime health separate from `verify.sh`

The new checker is a runtime diagnostic, not a provisioning verifier.

Rationale:

- `verify.sh` is intentionally broad and expensive. It checks assumptions that are valuable after setup or regression work, but too heavy for routine "is the box okay?" use.
- A fast check must not restart Gluetun, require BBC fixture content, or mutate wakeword configuration.

Alternatives considered:

- Extend `verify.sh` with a `--quick` mode: rejected because it keeps two very different contracts in one script and encourages accidental coupling between runtime health and provisioning assertions.
- Use only `systemctl is-active`: rejected because it loses the already-available Tier 2/3 readiness signals from resolver and Piper.

### 2. Implement the operator entrypoint as a deploy-side script that executes target-local loopback checks

The checker will live alongside the existing deploy tooling and use the `deploy/lib/remote.sh` abstraction to execute the actual checks against the target host. The script contract is therefore stable across laptop-managed VM targets now, while the underlying checks are still expressed as target-local loopback `curl` and `systemctl` operations that can later be moved on-device for Pi.

Rationale:

- This matches the current VM-first workflow without inventing a separate transport layer.
- The individual health contracts remain device-local and portable.
- It avoids changing the orchestrator/MCP API just to support an operator script.

Alternatives considered:

- Make the checker purely local to the guest only: rejected for now because the active workflow is laptop-driven against a VM.
- Route everything through orchestrator `/health`: rejected because wakeword is a separate local service and resolver already exposes richer state than orchestrator currently aggregates.

### 3. Define overall state as `healthy | degraded | failed`

The checker will classify results into three levels:

- `healthy`: all required checks pass
- `degraded`: services are reachable, but an expected capability is unavailable or reduced
- `failed`: a required service or endpoint is unavailable, malformed, or not running

Examples:

- resolver reachable but `vpn.connected=false` or `browser.running=false` → `degraded`
- wakeword enabled but no capture device visible → `degraded`
- orchestrator endpoint unreachable or wakeword health endpoint malformed → `failed`

Rationale:

- This separates "service down" from "service up but not fully usable".
- It preserves visibility into Tier 1-only fallback cases without pretending the device is fully healthy.

Alternative considered:

- Boolean healthy/unhealthy: rejected because it collapses Tier 2/3 degradation and service outages into the same operator outcome.

### 4. Add a loopback wakeword health endpoint in the existing Python service, with no new dependency

The wakeword container will expose a lightweight loopback-only `/health` endpoint from the existing process. The endpoint will report the loaded config and current runtime-readiness indicators, including whether wakeword is enabled, which input mode is active, whether capture/playback devices are visible when relevant, and whether the orchestrator health surface is reachable.

Representative response fields:

- `running`
- `enabled`
- `input_mode`
- `model`
- `confidence`
- `capture_ms`
- `capture_device`
- `capture_device_visible`
- `playback_device_visible`
- `orchestrator.reachable`
- `last_check`
- optional `reason`

Rationale:

- Wakeword is the only major local service without a machine-readable readiness surface.
- Its current verifier checks already define the operational signals we care about; the endpoint simply makes them available without log scraping.
- The Python standard library is enough for a small local HTTP server, so no new dependency is required.

Alternatives considered:

- Keep wakeword as a `systemctl`-only check: rejected because it cannot distinguish disabled mode, missing audio devices, and orchestrator reachability.
- Add a second helper process just for health: rejected as needless moving parts.

### 5. Use existing service-local health surfaces directly

The checker will consume:

- orchestrator `/health`
- resolver `/health`
- Piper `/health`
- wakeword `/health` (new)
- `systemctl is-active` for the corresponding services

The checker will not call deeper action routes like `/play`, `/resolve`, `/speak`, or fixture-mode wakeword flows.

Rationale:

- Runtime health should be side-effect free.
- The deeper behavioural checks already belong to `verify.sh` and test fixtures.

### 6. Default to a terse human summary, with JSON behind an explicit flag

The checker will print a terse human summary by default and will expose the full machine-readable payload through an explicit `--json` mode.

Rationale:

- The main operator use case is a quick day-to-day answer, not piping JSON on every run.
- Keeping JSON available preserves automation and debugging value without making the default output noisy.

Alternative considered:

- JSON-only output: rejected because it optimizes for tooling over the primary operator workflow.

## Risks / Trade-offs

- [Two operational tools could drift] → Keep `verify.sh` as the deep verifier and explicitly scope the new checker to fast runtime health only.
- [Wakeword health is still a snapshot, not a guarantee of the next live capture] → Report current readiness only; keep fixture/live E2E tests as the behavioural proof.
- [VM-first script location may not be the final Pi location] → Make the per-service health contracts loopback-local so the transport wrapper can change later without changing the health semantics.
- [Degraded vs failed thresholds may be disputed] → Encode required versus advisory checks explicitly and document the classification rules in the new capability spec.

## Migration Plan

1. Add the new `device-health` capability spec and the wakeword spec delta.
2. Add the wakeword loopback health endpoint and tests in `satellite/`.
3. Add the fast health-check script in `deploy/`, using existing remote-target resolution.
4. Update docs to position the new checker as the first-line runtime check and keep `verify.sh` as the deeper validation path.
5. When Pi hardware exists, reuse the same per-service contracts behind a Pi-specific invocation path instead of redesigning the health model.

Rollback is straightforward: the new script can be ignored, and the system can fall back to the existing per-service manual checks plus `deploy/satellite/verify.sh`.

## Open Questions

- Should orchestrator `/health` eventually embed richer local service details, or remain a thin process/dependency view while the operator checker aggregates across services?