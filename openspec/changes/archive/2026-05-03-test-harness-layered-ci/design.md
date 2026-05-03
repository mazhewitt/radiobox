## Context

`TEST_STRATEGY.md` defines the desired layers:

1. isolated unit tests
2. mocked component tests
3. single-layer live integration tests
4. composed live integration tests
5. wake-word end-to-end tests
6. later Pi hardware-parity tests

This change implements the laptop harness for those layers. The goal is not CI and not a new test taxonomy. The goal is one command a developer can run from the laptop that drives the appropriate local, Lima, and UTM targets.

The split target model is:

- **Laptop local process**: fastest unit/mocked coverage for Rust, resolver, and any local deploy-helper tests.
- **Lima VM**: disposable VM target for BBC/VPN/browser/resolver/orchestrator checks that do not require real audio. Lima is faster to rebuild and uses fewer resources than UTM, so it is the default live integration target.
- **UTM VM**: developer-managed VM target for full audio and wake-word end-to-end coverage. UTM is closer to the final audio path and is the laptop target for real audio passthrough, but the harness must not own its lifecycle.

This change is harness-only. It does not change runtime code, service APIs, container images, or deploy topology.

## Goals / Non-Goals

**Goals:**

- Make `make test-all` the single laptop entry point for the layered suite.
- Run local isolated unit and mocked component tests before any VM work.
- Run faster live integration layers against Lima where real audio is not required.
- Tear down the Lima test VM at the end of the run, including failure paths.
- Run full audio/wake-word end-to-end checks against an already-running, developer-managed UTM target.
- Never stop, delete, snapshot, start, or reconfigure UTM from the test harness.
- Keep resolver live integration tests skipped unless the harness explicitly sets `RADIOBOX_LIVE_INTEGRATION=1`.
- Document exact preconditions and target ownership rules in `deploy/TESTING.md`.

**Non-Goals:**

- Do not wire this change into GitHub Actions.
- Do not add scheduled/manual CI lanes.
- Do not automate Pi hardware-parity tests.
- Do not add new behavioural scenarios beyond invoking the tests that already exist or are immediately needed by the harness.
- Do not add an empty satellite pytest suite.
- Do not manage UTM lifecycle.
- Do not replace deploy scripts; the harness should call existing Lima/UTM deploy and verification scripts.

## Decisions

1. **Use `make test-all` as the single laptop command.**

   The existing proposal already used `make`, and the repository already relies on shell/deploy scripts. Keeping `make test-all` avoids adding a new task runner and gives contributors one command to remember.

   `test-all` is intentionally a laptop command, not a CI command in this change. It may require local virtualization, VPN credentials, BBC session state, Ollama, and a running UTM target depending on which layers are enabled.

2. **Run the suite in strict dependency order.**

   The command should stop at the first failed layer:

   1. local isolated unit tests
   2. local mocked component tests
   3. Lima-backed Gluetun/VPN/BBC readiness
   4. Lima-backed resolver Tier 1, Tier 2, Tier 3, and playback checks that can run without real audio
   5. Lima-backed orchestrator composed integration with real resolver and Ollama where applicable
   6. UTM-backed full e2e checks, including wake-word and real-audio paths

   This preserves diagnostic value. A wake-word failure should not be investigated before resolver, BBC, VPN, and orchestration have passed.

3. **Lima is harness-owned and disposable for this command.**

   The harness may create, provision, verify, and destroy a Lima test instance. It must register cleanup with a shell `trap` or equivalent so Lima is torn down when tests fail or the user interrupts the command.

   The harness should use a dedicated test instance name, not a developer's daily-driver Lima instance, unless the user explicitly overrides it.

4. **UTM is developer-owned.**

   UTM has heavier resource use and is the closest laptop target for real audio. The harness may connect to it over the documented provider path, but it must treat it as an external dependency.

   Allowed UTM actions:

   - read required environment variables such as provider, host, user, and deploy path
   - run verification and e2e commands over the existing remote/deploy abstraction
   - fail with a clear precondition message when UTM is unavailable

   Forbidden UTM actions:

   - start or stop the UTM VM
   - delete or recreate the UTM VM
   - change UTM VM settings
   - reset snapshots
   - assume exclusive ownership of audio devices beyond the test command's normal remote process usage

5. **Resolver live tests remain explicitly gated.**

   `bbc-sounds.integration.test.ts` should use the same `RADIOBOX_LIVE_INTEGRATION` gate pattern as `resolver.integration.test.ts`. The top-level harness sets that flag only for the Lima/UTM live stages.

6. **Separate target selection from test semantics.**

   Tests should continue to express the logical layer they validate. The harness decides whether that test runs locally, on Lima, or against UTM.

   For example, resolver Tier 2 live tests validate resolver-to-BBC behaviour and should not become "Lima tests" in their names or assertions. Lima is the current execution target, not the system contract.

## Proposed Command Shape

`make test-all` should roughly expand to:

1. `cargo test`
2. `cd resolver && npm run build`
3. `cd resolver && npm test`
4. local deploy-helper tests where they are offline
5. create/provision disposable Lima test VM
6. run Gluetun/VPN readiness and resolver live integration against Lima
7. run orchestrator composed integration against Lima
8. tear down Lima
9. run UTM full e2e checks against the developer-managed UTM target, if configured as required for the full run

The exact scripts can be factored as Make targets or shell scripts, but the user-facing entry point remains one command.

## UTM Precondition Handling

Full e2e requires UTM. The harness should fail clearly before the UTM stage if the required UTM configuration is absent, unless a documented skip flag is supplied for a partial run.

Acceptable examples:

- `make test-all` runs the full suite and requires UTM configuration.
- `make test-all SKIP_UTM_E2E=1` runs local + Lima layers only and prints that full e2e was skipped.

The default should favour correctness: if the command claims to run all tests, missing UTM should be a precondition failure rather than a silent skip.

## Risks / Trade-offs

- **Longer local runtime.** A full laptop run will be slower than the old offline-only path because it provisions Lima and runs UTM e2e. This is intentional: this command is for "run the whole layered suite", not fast PR feedback.
- **Lima cleanup risk.** Automatic cleanup must target only the dedicated test instance. The harness should make the instance name explicit and avoid touching existing developer instances by default.
- **UTM availability.** The harness cannot make UTM ready by itself. It should fail with actionable precondition output rather than trying to manage UTM.
- **Audio variability.** UTM real-audio tests may still vary by host audio state. That is why Lima remains the faster target for non-audio live coverage, and UTM is reserved for full e2e.

## Migration Plan

1. Land resolver gating and package-script changes first so local offline tests are stable.
2. Add the top-level `make test-all` orchestration for local tests.
3. Add the Lima create/provision/test/cleanup stage using a dedicated test instance name.
4. Add the UTM full e2e stage using the existing remote/deploy provider variables.
5. Add `deploy/TESTING.md` with the single-command runbook, Lima lifecycle, UTM ownership rule, required variables, and partial-run skip flag.
6. Verify that Lima is torn down after both success and failure.
7. Verify that UTM remains running and untouched after success and failure.

No data migration or runtime deploy migration is required.

## Open Questions

- Exact name of the partial-run flag for skipping UTM full e2e. Current preference: `SKIP_UTM_E2E=1`.
- Whether the Lima stage should reuse `deploy/satellite/setup-lima.sh` directly or wrap it in a smaller test-specific script that creates a dedicated instance and always tears it down.
