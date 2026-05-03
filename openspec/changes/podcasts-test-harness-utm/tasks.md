## 1. Resolver live integration tests (Lima, vm)

- [x] 1.1 Create `resolver/tests/integration/podcast.integration.test.ts` with `describeLive`-gated tests that POST `{ kind: "podcast", name: "<known-name>" }` to `/play` and assert Tier 1 RSS resolution for "in our time" (b006qykl) and "womens hour" (b006qpgr) — more-or-less (b006qshd) replaced after discovering live BBC RSS feed returns 404 for that programme ID
- [x] 1.2 Add a test for unknown podcast name returning HTTP 404 with `kind: "unknown_entity"`
- [x] 1.3 Add a test verifying that a successful Tier 1 resolution does not trigger Tier 3 fallback (no `tried` entries with tier3)
- [x] 1.4 Run the new integration tests against the Lima resolver — all 5 tests pass: in our time (200, tier1), womens hour (200, tier1), unknown podcast (404), no spurious tier3 fallback, play/stop cleanup transition

## 2. UTM e2e podcast fixture script (UTM, vm)

- [x] 2.1 Create `deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh` following the pattern of `play-stop-fixture-e2e.sh`, testing at least 2 podcasts ("in our time" and "womens hour") through orchestrator `/listen` with `tool == "play_podcast"` assertions — more-or-less (b006qshd) replaced with womens hour (b006qpgr) since b006qshd RSS feed is dead
- [x] 2.2 Add graceful skip when required WAV fixture files (`sounds/play-in-our-time.wav`, `sounds/play-womens-hour.wav`) are missing
- [x] 2.3 Wire the new fixture script into `deploy/test-all.sh` UTM stage (`run_utm` function) so it runs alongside existing fixture scripts

## 3. WAV fixture recordings (mac-studio)

- [x] 3.1 `sounds/play-in-our-time.wav` recorded
- [x] 3.2 `sounds/play-womens-hour.wav` already exists in repo (76426 bytes, Apr 18)

## 4. Documentation & Verification

- [x] 4.1 Update `deploy/TESTING.md` to document podcast live integration tests and their network requirements
- [x] 4.2 Verify all three layers: `make test-local` ✓ (all 88+76+54+33 tests pass); Lima resolver integration ✓ (5/5 podcast tests pass); UTM podcast fixture ✓ (both podcasts play & stop cleanly). **Bug found & fixed:** Tier 1 podcast `ContentRef` in `playRoute.ts` was missing `cookieRequired: false`, causing the full BBC cookie jar to overflow ffmpeg's header limit on `open.live.bbc.co.uk` RSS URLs — same "overlong headers" issue as the live radio Cloudfront fix.

## 5. Bug fix (discovered via test harness)

- [x] 5.1 `resolver/src/playRoute.ts`: Added `cookieRequired: false` to Tier 1 podcast `ContentRef` (line 195). Tier 1 RSS podcast URLs resolve to `open.live.bbc.co.uk` which `isBbcRelatedUrl()` matches, triggering cookie attachment. The full BBC cookie header overflows ffmpeg's guard and causes `mpv exited unexpectedly with code 2`. Podcast MP3s don't need BBC authentication — same pattern as the existing live radio Cloudfront fix.