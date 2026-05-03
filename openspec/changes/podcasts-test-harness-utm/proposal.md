## Why

Podcast playback (Tier 1 RSS → Tier 3 fallback) has no live integration coverage. Every podcast test is mocked against stub fetch responses or in-memory catalog lookups. The UTM e2e stage tests only one podcast ("play desert island discs") through the full orchestrator path. Before expanding the podcast catalog or adding features, the existing podcast resolution pipeline needs live regression coverage in both the Lima resolver tests and the UTM full-stack fixtures.

## What Changes

- Add live resolver integration tests for Tier 1 RSS podcast resolution against real BBC podcast feeds
- Add a resolver live integration test for the Tier 1 → Tier 3 fallback path (RSS 404/empty → browser search)
- Add a dedicated `play-stop-podcast-fixture-e2e.sh` UTM fixture that verifies at least 2 podcast titles end-to-end
- Ensure the test harness correctly gates podcast live tests behind `RADIOBOX_LIVE_INTEGRATION=1`
- Fix any podcast resolution bugs discovered via newly-visible integration coverage
- Document podcast test expectations in `deploy/TESTING.md`

## Capabilities

### New Capabilities

- `podcast-live-tests`: Live resolver integration tests for Tier 1 podcast RSS resolution and Tier 1→3 fallback, plus UTM e2e podcast fixtures. Tests verify resolver `/play` with `kind: "podcast"` against real BBC feeds using known programme IDs.

### Modified Capabilities

- `test-harness`: Add podcast-specific live integration test cases to the Lima resolver live integration stage, and add a podcast fixture e2e script to the UTM full e2e stage.

## Impact

- **resolver/tests/integration/**: New live integration test file for podcast resolution
- **deploy/satellite/tests/**: New podcast fixture e2e script
- **deploy/test-all.sh**: UTM stage may reference new podcast e2e script
- **deploy/TESTING.md**: Document podcast test expectations
- **resolver/src/**: Any bug fixes discovered during live test execution
- **No breaking changes**: All existing tests continue to run as before