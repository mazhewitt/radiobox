## 1. Resolver Test Gating

- [ ] 1.1 [resolver] Add a `RADIOBOX_LIVE_INTEGRATION=1` gate to `resolver/tests/integration/bbc-sounds.integration.test.ts` matching the pattern in `resolver.integration.test.ts`, so the suite skips cleanly without a running resolver, VPN, or BBC session.
- [ ] 1.2 [resolver] Split `resolver/package.json` scripts so `npm test` runs only offline unit and contract tests, and add `npm run test:integration:live` that sets `RADIOBOX_LIVE_INTEGRATION=1` and runs the gated live integration tests.
- [ ] 1.3 [resolver] Verify on a clean clone with no VM/VPN/BBC that `npm install && npm test` passes inside `resolver/`.

## 2. Top-Level Makefile

- [ ] 2.1 [repo] Add a top-level `Makefile` with `test-all` target running, in order: cargo test for the workspace, resolver `npm install` (idempotent) plus `npm test`. The target must pass on a clean clone.
- [ ] 2.2 [repo] Add a `test-live-vm` Make target that prints the documented Lane B invocation list and runs the live resolver and orchestrator integration commands gated by `RADIOBOX_LIVE_INTEGRATION` and `RESOLVER_URL`.
- [ ] 2.3 [repo] Add `help` and `.PHONY` declarations so `make` with no arguments prints the available targets and short descriptions.
- [ ] 2.4 [repo] Document the Make targets in the project `README.md` under a "Testing" section pointing to `TEST_STRATEGY.md` and `deploy/TESTING.md`.

## 3. CI Lane A

- [ ] 3.1 [ci] Update `.github/workflows/ci.yml` to invoke `make test-all` on every pull request and on pushes to `main`.
- [ ] 3.2 [ci] Cache the resolver `node_modules` and the Rust target directory to keep PR feedback under a reasonable budget.
- [ ] 3.3 [ci] Verify Lane A runs green on a representative PR before merging this change.

## 4. Lane B Documentation

- [ ] 4.1 [deploy] Add `deploy/TESTING.md` documenting Lane B invocation: live resolver integration, orchestrator live integration, deploy-side E2E scripts (`play-stop-fixture-e2e.sh`, `wakeword-stop-fixture-e2e.sh`), and verification scripts.
- [ ] 4.2 [deploy] Cross-link `deploy/TESTING.md` from `TEST_STRATEGY.md` and from the `README.md` Testing section.
- [ ] 4.3 [deploy] State the UK VPN, BBC session, Chromium, and Ollama preconditions explicitly in `deploy/TESTING.md`, with a note that `nordvpn_bbc_block` constraints apply to live BBC playback.

## 5. Verification

- [ ] 5.1 [mac-studio] Confirm `make test-all` is green on a clean clone with no VM running.
- [ ] 5.2 [mac-studio] Confirm `cd resolver && npm test` is green without `RADIOBOX_LIVE_INTEGRATION` set.
- [ ] 5.3 [mac-studio] Confirm `cd resolver && RADIOBOX_LIVE_INTEGRATION=1 npm run test:integration:live` runs the gated suite when invoked explicitly with the documented preconditions.
- [ ] 5.4 [vm] Confirm `make test-live-vm` against Lima exercises the documented live commands and skips paths that are not applicable.
- [ ] 5.5 [ci] Confirm the updated `.github/workflows/ci.yml` runs `make test-all` and gates merging on its result.
