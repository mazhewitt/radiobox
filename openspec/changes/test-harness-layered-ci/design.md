## Context

`TEST_STRATEGY.md` describes the target layered test system but the current repository wiring does not match it. Three concrete problems block the strategy from taking effect:

1. `resolver/tests/integration/bbc-sounds.integration.test.ts` is not gated behind `RADIOBOX_LIVE_INTEGRATION`, so `npm test` fails on a clean clone with no VM, no VPN, and no BBC session. The companion file `resolver.integration.test.ts` already implements the correct gate pattern, so the precedent exists in-tree.
2. There is no single entry point that runs the full offline matrix (Rust workspace + resolver offline). Contributors and CI must remember and combine multiple commands.
3. `.github/workflows/ci.yml` runs only `cargo test -p radiobox-orchestrator --test level4_e2e`, so the rest of the offline coverage does not gate PRs even though it would pass on a clean clone today.

The deploy-side E2E scripts produced by the `wakeword-stop-e2e-diagnostics` change (`deploy/satellite/tests/play-stop-fixture-e2e.sh`, `wakeword-stop-fixture-e2e.sh`) belong in Lane B and need a documented invocation point, not a new CI workflow yet.

This change is harness-only. It does not change runtime code, container images, or deploy scripts.

## Goals / Non-Goals

**Goals:**

- Make `make test-all` the canonical clean-clone offline entry point and have it pass on a developer machine with only local toolchains installed.
- Make `make test-live-vm` the canonical live entry point and document its preconditions in one place.
- Bring the resolver test suite in line with the existing offline/live gate pattern by closing the `bbc-sounds.integration.test.ts` gap.
- Make Lane A in CI gate every PR by running `make test-all`.
- Provide a documented invocation list for Lane B without yet adding a scheduled or dispatch-only workflow.

**Non-Goals:**

- Do not add new test scenarios. Existing tests are wired in their existing form.
- Do not change which tests are offline vs live beyond the one resolver file currently mis-gated.
- Do not add a Python pytest harness for satellite. Defer until satellite has Python tests to run.
- Do not add Lane B CI scheduling. Defer until Lane A is stable and the live preconditions are reliably reproducible.
- Do not add Lane C Pi hardware-parity tests. Defer until hardware is deployed.
- Do not introduce a task runner other than `make` (no `just`, no `task`, no npm-script-as-orchestrator).

## Decisions

1. **Use `make` as the top-level entry point.**

   Make is already universally available on developer machines and CI runners and matches the existing shell-script style under `deploy/`. The Makefile delegates to existing tools (`cargo`, `npm`, deploy scripts) and adds no logic of its own.

   Alternative considered: `just` or `task`. Rejected because they add a tool dependency for no benefit beyond ergonomics, and the project already uses shell scripts for deploy orchestration.

   Alternative considered: a top-level npm script. Rejected because the offline path is multi-language and the resolver's package.json is already overloaded with test variants.

2. **Gate `bbc-sounds.integration.test.ts` with the same env-var pattern as `resolver.integration.test.ts`.**

   The companion file uses `if (!process.env.RADIOBOX_LIVE_INTEGRATION) describe.skip(...)`. Reusing that pattern keeps both live integration tests symmetric and avoids inventing a new flag.

   Alternative considered: split the file into a separate Vitest project. Rejected because it adds harness complexity for one file and duplicates Vitest configuration.

3. **Split `resolver/package.json` test scripts into offline default and live opt-in.**

   - `npm test` (default, called by `make test-all`) — runs offline unit and contract tests only.
   - `npm run test:integration:live` — runs the live-gated integration tests with `RADIOBOX_LIVE_INTEGRATION=1` set.

   This matches the convention already used by other Node/TypeScript projects in the broader ecosystem and is unambiguous from a test-runner perspective.

   Alternative considered: keep one `npm test` and rely solely on env-var gating. Rejected because it conflates "run everything that should be run" with "everything that can be run", and the live tests have heavy preconditions that should be invoked explicitly.

4. **Keep deploy-side E2E scripts in Lane B only.**

   `play-stop-fixture-e2e.sh` and `wakeword-stop-fixture-e2e.sh` require a deployed VM target and do not run on a clean clone. They belong in `make test-live-vm` or in `deploy/TESTING.md` documentation, not in `make test-all`.

   Alternative considered: shim-mode the scripts to skip cleanly when no VM is configured and include them in Lane A. Rejected because they already skip cleanly, but they still require shell tooling and `deploy/lib/remote.sh` to load, and the value of running a no-op in CI is low.

5. **Defer Lane B CI workflow.**

   Lane B requires a live VM with VPN and BBC session, which CI runners do not have. A workflow_dispatch-only or nightly cron lane is meaningful but introduces operational concerns (runner secrets, BBC auth state, runtime cost) that warrant their own change.

   Alternative considered: add a workflow_dispatch stub that documents the invocation. Rejected because a CI workflow that cannot run from CI's own runners is documentation in disguise; `deploy/TESTING.md` is the right home.

6. **Defer satellite pytest stub.**

   There are no Python unit tests committed for `satellite/src/wakeword.py` today. Adding an empty pytest harness now creates a maintenance surface with no coverage. Wire pytest into `make test-all` in a follow-up change at the same time as the first real Python test.

   Alternative considered: add an empty pytest harness now. Rejected because empty harnesses tend to drift and obscure the lack of coverage rather than highlighting it.

## Risks / Trade-offs

- **Make availability on Windows.** The project's documented dev environment is macOS (Lima) and Linux. Windows is not a supported developer platform and the Makefile is acceptable accordingly. If Windows support becomes a goal, a portable script wrapper can be added later.
- **CI runtime growth.** Lane A includes the full Rust workspace and resolver offline tests. This is a larger CI footprint than today's narrow `level4_e2e` invocation. The trade-off is intentional — PRs should fail fast on broken offline coverage rather than passing CI and breaking on first dev-machine run.
- **Live integration drift.** Without a Lane B CI workflow, BBC/Akamai/VPN drift will only surface during manual runs. This is acceptable for now because the `nordvpn_bbc_block` constraint means Lane B is operator-driven anyway, but a scheduled lane is a likely follow-up once the VPN-vs-BBC story stabilises.

## Migration Plan

This change is additive at the harness layer. Existing local invocations (`cargo test`, `cd resolver && npm test`) continue to work; `npm test` becomes faster and greener for clean clones rather than slower or noisier.

1. Land the Makefile and resolver package.json changes together so `make test-all` is green from the first commit.
2. Land the `bbc-sounds.integration.test.ts` gate in the same commit so `npm test` in `resolver/` does not regress.
3. Update CI in the same change. The new workflow runs `make test-all`; if the workflow fails on its first PR, the change is not landed.
4. Add `deploy/TESTING.md` describing Lane B invocation. Cross-link from `TEST_STRATEGY.md` so contributors find both the strategy and the runbook.

No data migration, no deploy migration, no rollback plan needed beyond reverting the change.

## Open Questions

- Whether to teach `make test-all` to install missing toolchains (e.g. `npm install` on first run) or to require pre-installed toolchains and fail fast. Current preference: fail fast and document required tools, matching the existing assumption that contributors set up their environment manually. Revisit if onboarding friction is reported.
