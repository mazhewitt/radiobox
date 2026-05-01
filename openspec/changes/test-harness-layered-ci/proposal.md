## Why

`TEST_STRATEGY.md` defines a layered test model (unit → contract → fixture E2E → live VM → hardware parity), but the current harness does not reflect it:

- `npm test` in `resolver/` runs `bbc-sounds.integration.test.ts` unconditionally, requiring a running resolver, UK VPN, BBC session, and Chromium, so it fails on a clean clone.
- There is no single command that runs the full default offline path across Rust, resolver, and (future) satellite.
- CI runs only `cargo test -p radiobox-orchestrator --test level4_e2e`, so most existing offline coverage does not gate PRs.
- Live tests, offline tests, and deploy-side E2E scripts are gated inconsistently — some by env var, some by `--ignored`, some not at all.
- The fixture E2E scripts produced by `wakeword-stop-e2e-diagnostics` are not yet wired into any default or live lane.

## What Changes

- Add a top-level `Makefile` with `test-all` (offline default) and `test-live-vm` (opt-in live) targets.
- Gate `resolver/tests/integration/bbc-sounds.integration.test.ts` behind `RADIOBOX_LIVE_INTEGRATION=1`, matching the existing `resolver.integration.test.ts` pattern.
- Split `resolver/package.json` so default `npm test` runs only offline; add `npm run test:integration:live` for the gated live path.
- Update `.github/workflows/ci.yml` to run `make test-all` on every PR (Lane A).
- Document Lane B (manual/scheduled live VM) invocation in `deploy/TESTING.md`, including UK VPN preconditions and the deploy-side E2E scripts.
- Defer Lane B CI scheduling and Lane C (Pi hardware parity) to follow-up changes.

## Capabilities

### New Capabilities

- `test-harness`: defines the layered test taxonomy, default vs live gating, the `make test-all` / `make test-live-vm` entry points, and CI lane mapping.

### Modified Capabilities

- None. This change introduces harness/process structure; no runtime behavior or API surface is affected.

## Impact

- Adds a top-level `Makefile`.
- Modifies `resolver/package.json` test scripts.
- Adds a `RADIOBOX_LIVE_INTEGRATION=1` gate at the top of `resolver/tests/integration/bbc-sounds.integration.test.ts`.
- Updates `.github/workflows/ci.yml` to invoke `make test-all`.
- Adds `deploy/TESTING.md` documenting Lane B invocation.
- No runtime code, container, or deploy-script changes.
- No changes to existing test file locations or test contents beyond the live-gate skip.

## Out of Scope

- Lane B CI scheduling (workflow_dispatch / nightly cron) — deferred.
- Lane C Pi hardware-parity suite — deferred until ReSpeaker hardware is deployed.
- Satellite Python pytest harness — deferred until satellite has Python tests worth wiring.
- ALSA/dmix audio configuration — separate satellite-audio concern.
- New scenario coverage — feature changes add scenarios; this change is plumbing only.
- Migrating golden-WAV layout — keep current location, only wire it into Lane A.
