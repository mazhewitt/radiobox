## 1. Resolver Test Gating

- [x] 1.1 [resolver] Add a `RADIOBOX_LIVE_INTEGRATION=1` gate to `resolver/tests/integration/bbc-sounds.integration.test.ts` matching the pattern in `resolver.integration.test.ts`, so the suite skips cleanly without a running resolver, VPN, BBC session, or Chromium.
- [x] 1.2 [resolver] Split `resolver/package.json` scripts so `npm test` runs only offline unit/mocked tests, and add `npm run test:integration:live` for explicitly gated live resolver tests.
- [x] 1.3 [resolver] Verify `cd resolver && npm test` passes with no VM, VPN, BBC session, running resolver, or Chromium.

## 2. Single Laptop Command

- [x] 2.1 [repo] Add or update a top-level `Makefile` so `make test-all` is the single laptop command for the layered suite.
- [x] 2.2 [repo] Make `make test-all` run local isolated unit tests first, including `cargo test`, resolver build, and resolver offline tests.
- [x] 2.3 [repo] Wire local mocked component tests into the local stage where they already exist.
- [x] 2.4 [repo] Ensure local stages run before any Lima or UTM target is contacted.
- [x] 2.5 [repo] Add `help` and `.PHONY` declarations so `make` with no arguments prints available targets and short descriptions.

## 3. Lima Disposable Live Stages

- [x] 3.1 [repo/deploy] Add a Lima-backed stage to `make test-all` that uses a dedicated test instance name by default.
- [x] 3.2 [repo/deploy] Provision the Lima test instance with the Radiobox services needed for Gluetun, Chromium, resolver, orchestrator, and Piper/null-audio live checks.
- [x] 3.3 [repo/deploy] Run Gluetun/VPN/BBC readiness checks against Lima.
- [x] 3.4 [repo/deploy] Run resolver live Tier 1, Tier 2, Tier 3, and non-real-audio playback checks against Lima with `RADIOBOX_LIVE_INTEGRATION=1`.
- [x] 3.5 [repo/deploy] Run composed orchestrator live checks against Lima where real audio is not required.
- [x] 3.6 [repo/deploy] Register cleanup so the dedicated Lima test instance is torn down on success, failure, or interrupt.
- [x] 3.7 [repo/deploy] Guard cleanup so it does not stop or delete any Lima instance other than the dedicated test instance.

## 4. UTM Developer-Managed Full E2E Stage

- [x] 4.1 [repo/deploy] Add a UTM-backed stage to `make test-all` that connects through the existing remote/deploy provider variables.
- [x] 4.2 [repo/deploy] Require the UTM target to already be running and reachable before the UTM stage begins.
- [x] 4.3 [repo/deploy] Run full wake-word/audio end-to-end scripts against UTM, including `deploy/satellite/tests/wakeword-fixture-e2e.sh` and `deploy/satellite/tests/wakeword-stop-fixture-e2e.sh`.
- [x] 4.4 [repo/deploy] Include `deploy/satellite/tests/play-stop-fixture-e2e.sh` in the UTM stage when real audio/playback validation is required.
- [x] 4.5 [repo/deploy] Ensure the harness never starts, stops, deletes, snapshots, restores, or reconfigures the UTM VM.
- [x] 4.6 [repo/deploy] Make missing UTM configuration fail clearly by default.
- [x] 4.7 [repo/deploy] Add an explicit partial-run flag, such as `SKIP_UTM_E2E=1`, that skips UTM full e2e and prints that the run was partial.

## 5. Documentation

- [x] 5.1 [deploy] Add or update `deploy/TESTING.md` documenting `make test-all`, required local toolchains, Lima prerequisites, UTM prerequisites, BBC/VPN credentials, BBC session state, Ollama, Chromium, and audio assumptions.
- [x] 5.2 [deploy] Document that Lima is disposable and torn down by the harness.
- [x] 5.3 [deploy] Document that UTM is developer-managed and never lifecycle-managed by the harness.
- [x] 5.4 [deploy] Document the partial-run UTM skip flag and how its result should be interpreted.
- [x] 5.5 [repo] Cross-link `deploy/TESTING.md` from `TEST_STRATEGY.md` and the README Testing section.

## 6. Verification

- [x] 6.1 [laptop] Confirm `cd resolver && npm test` is green without `RADIOBOX_LIVE_INTEGRATION` set.
- [x] 6.2 [laptop] Confirm `make test-all SKIP_UTM_E2E=1` runs local + Lima stages and tears down the dedicated Lima test instance on success.
- [x] 6.3 [laptop] Inject or simulate a Lima-stage failure and confirm the dedicated Lima test instance is still torn down.
- [x] 6.4 [laptop] Confirm `make test-all` fails clearly when UTM configuration is absent and `SKIP_UTM_E2E` is not set.
- [x] 6.5 [utm] Confirm `make test-all` runs full UTM e2e when the developer-managed UTM target is already running.
- [x] 6.6 [utm] Confirm the UTM VM remains running and is not lifecycle-mutated after success, failure, or interrupt.
- [x] 6.7 [repo] Confirm no GitHub Actions workflow is added or modified by this change.

## 7. Follow-ups (out of this change's scope)

- [ ] 7.1 [resolver] On the disposable Lima profile, BBC Sounds live integration tests (`bbc-sounds.integration.test.ts`, `resolver.integration.test.ts`) still fail on `POST /snapshot`, `POST /search`, and `GET /resolve/on-demand` because cold Lima Chromium exits trigger BBC's anti-scrape "error 404 - oops" page on first hit while the long-lived UTM target serves them normally. `POST /login`, `POST /navigate`, `Session persistence`, and `POST /playback/play` (browser click) now pass on UTM, so the cookie/storage-state and routing layers are fine. (Investigation update during 6.2 verification: three originally-suspected failures turned out to be unrelated test-side bugs — wrong `systemctl` unit name, over-strict `/playback/play` state assertion, and `--poolOptions.forks.singleFork` interleaving the two integration files into one shared-browser fork — and were fixed in commit `2d733ff`.) For the remaining Lima content-access flakiness, options: (a) make the live integration tests robust to BBC challenge pages (retry/backoff, accept content-or-error template), (b) seed the Lima Chromium with a pre-warmed storage-state fixture, or (c) document that the live BBC suite is a UTM-only gate.
- [ ] 7.2 [repo/deploy] When the test harness is killed forcibly mid-run, `limactl hostagent` and the resolver SSH port-forwarder can survive as orphaned processes holding `127.0.0.1:3000/8080/9222`. Next run fails to set up Lima static port forwarding. Investigate adding a pre-flight check in `run_lima` that detects and clears stale forwarders, or registering a host-side cleanup that survives SIGKILL of the parent.
