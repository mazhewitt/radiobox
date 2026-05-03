## Context

Podcast playback currently has only mocked unit tests. `resolver/tests/tiers/tier1Rss.test.ts` tests `resolvePodcast` with stubbed `fetch`, and `resolver/tests/resolve.test.ts` mocks the entire tier1 module. The UTM e2e stage (`play-stop-fixture-e2e.sh`) tests exactly one podcast ("desert island discs") through the full orchestrator → resolver → mpv path using a pre-recorded `.wav` fixture played via `/listen`. There is no live integration test that calls the resolver `/play` endpoint with `kind: "podcast"` and validates real BBC RSS feed responses.

The existing test harness (`deploy/test-all.sh`) runs resolver live integration tests under Lima via `npm run test:integration:live`, which gates on `RADIOBOX_LIVE_INTEGRATION=1`. The UTM stage runs 4 fixture scripts sequentially. Adding podcast tests follows the same patterns.

## Goals / Non-Goals

**Goals:**
- Add live resolver integration tests that POST `{ kind: "podcast", name: "<known-podcast>" }` to the resolver `/play` endpoint and verify successful Tier 1 RSS resolution with correct programme_id and playing state
- Test at least 2 podcast names that resolve via Tier 1 RSS (different programme IDs) and 1 that exercises the Tier 1→3 fallback path (RSS → browser search)
- Add a UTM e2e fixture script (`play-stop-podcast-fixture-e2e.sh`) that verifies at least 2 podcasts end-to-end through the orchestrator `/listen` → STT → `/play` pipeline
- Wire the new UTM fixture into `deploy/test-all.sh`'s UTM stage
- Document podcast test expectations in `deploy/TESTING.md`

**Non-Goals:**
- Adding new podcast mappings to the catalog (only testing existing ones)
- Testing Tier 2 MediaSelector for podcasts (podcasts use Tier 1 RSS → Tier 3 browser, no Tier 2)
- Modifying the orchestrator's podcast tool (only testing existing behavior)
- Adding podcast tests to the mocked/offline test suite (already covered)
- CI integration (still a laptop-only test harness per spec)
- Pi hardware parity

## Decisions

### Decision 1: New integration test file rather than extending existing files

**Choice:** Create `resolver/tests/integration/podcast.integration.test.ts` as a standalone file.

**Rationale:** The existing `bbc-sounds.integration.test.ts` focuses on browser-based tests (navigation, a11y snapshot, browser playback). Podcast RSS resolution is a distinct resolver path that uses `fetch` directly, not the browser. Separating them keeps each file focused and prevents the BBC Sounds file from growing unwieldy. The `describeLive` helper already supports multiple test files in the integration directory.

**Alternatives considered:**
- Extend `resolver/tests/resolve.test.ts`: Rejected — that file is for offline mocked tests (no `describeLive`), and mixing live and mocked tests in one file would require confusing gate logic.
- Extend `bbc-sounds.integration.test.ts`: Rejected — BBC Sounds tests require a VPN-connected Chrome, podcast RSS tests only need network access to `podcasts.files.bbci.co.uk`.

### Decision 2: UTM fixture script pattern matches existing `play-stop-fixture-e2e.sh`

**Choice:** Create `deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh` using the same `stage_fixture`, `assert_play_response`, and `assert_stop_response` pattern as the existing `play-stop-fixture-e2e.sh`.

**Rationale:** The existing fixture pattern for "desert island discs" already works. The podcast version uses different `.wav` fixtures (e.g., `play-in-our-time.wav`, `play-more-or-less.wav`) but follows the same structure: stage WAV file, POST to `/listen`, assert the response contains expected podcast_id, wait for playing state, then stop and verify cleanup. Reusing the pattern minimizes risk and keeps the test suite consistent.

**Alternatives considered:**
- Extend the existing script with more podcasts: Rejected — the existing script tests "desert island discs" as its sole fixture. Adding more podcasts there would make it harder to track which fixture failed. Separate scripts compose cleanly with the UTM stage's sequential execution model.
- Create a single multi-podcast fixture: Rejected — one fixture per podcast (or pair) keeps failure attribution clear. The UTM stage already runs 4 scripts sequentially, and 5 or 6 doesn't change the runtime meaningfully.

### Decision 3: Podcast Tier 1→3 fallback test only in Lima resolver tests

**Choice:** The Tier 1→3 fallback test (RSS unavailable → browser search) runs only in the Lima resolver live integration, not in UTM.

**Rationale:** The fallback path exercises browser-based search and MediaSelector VPID extraction. These have high latency and introduce VPN + browser dependencies that are already tested in the BBC Sounds integration tests. Lima is the correct layer for these because:
- Lima runs VPN + Chromium + resolver in the disposable VM
- The resolver `/play` endpoint is the primary code under test
- UTM tests are reserved for the full audio path (orchestrator → STT → TTS), where real audio device behavior matters

The UTM fixture tests the happy path (Tier 1 RSS) through the orchestrator, which exercises the complete voice pipeline end-to-end.

### Decision 4: No new dependencies

**Choice:** No new npm packages, Rust crates, or system packages.

**Rationale:** The existing test infrastructure already supports everything needed: `describeLive` in vitest, `post` helper for resolver endpoints, `curl` for UTM fixtures, and `python3` for JSON assertions. Podcast RSS tests only need `fetch`, which is Node built-in. No reason to add new dependencies for test code.

### Decision 5: `play_radio` vs `play_podcast` tool name in e2e fixtures

**Choice:** UTM fixtures assert `tool == 'play_podcast'` in the orchestrator response.

**Rationale:** The existing `play-stop-fixture-e2e.sh` tests "play desert island discs" and asserts `tool == 'play_podcast'` (line 94 of that script). This is already the correct tool name. The new fixture will use the same assertion. No orchestrator changes needed.

## Risks / Trade-offs

- **BBC feed instability:** Real BBC RSS feeds could return 503, change structure, or remove episodes during test runs → Lima resolver tests will fail as `tier_exhausted` rather than unknown errors, and the diagnostic output from `emit_diagnostics` (already in UTM fixtures) will log resolver state and journal for debugging. Tests will not be flaky in the mocked layer.
- **Network requirement for Lima tests:** Lima resolver live tests require network access to `podcasts.files.bbci.co.uk` from inside the Lima VM → This is already the case for Lima live integration (VPN + BBC connectivity), but podcast RSS tests don't require VPN, so they work even when VPN is down. The Limactl host networking (`host.lima.internal`) handles this automatically.
- **Test execution time:** Each additional UTM fixture adds 30-60 seconds of runtime → Acceptable; the full UTM suite already takes minutes, and 1 more fixture script is negligible.
- **New `.wav` fixtures needed:** UTM test needs recordings of "play in our time" and "play more or less" → Must be recorded with the same wake-word cadence as existing fixture `.wav` files. If `.wav` files are missing, the fixture script skips gracefully (existing pattern from `play-stop-fixture-e2e.sh` lines 25-29).