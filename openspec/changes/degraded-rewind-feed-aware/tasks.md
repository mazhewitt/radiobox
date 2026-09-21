## 1. Implementation

- [x] 1.1 `liveFeedOfUrl(url)` in `tier2MediaSelector.ts`
- [x] 1.2 `buildShimManifest(stationId, feed)` + per-feed variant cache key
- [x] 1.3 `masterUrlContentRef` reads `?feed=ww` off the shim URL
- [x] 1.4 `swapMasterToShimAndSeekBody` stamps `?feed=ww` on WW sessions only
- [x] 1.5 `/live-shim/:stationId.m3u8` passes `feed` through

## 2. Verification

- [x] 2.1 Unit tests for all three paths (resolution, auto-swap, watchdog respawn)
- [x] 2.2 Unit test that a UK session's URLs are exactly today's
- [x] 2.3 VM run with the resolver pointed at the WW base directly (no VPN needed) — 2026-09-21 on the Fusion VM, see the .scratch comment
- [x] 1.x (loop follow-up) `/live-shim` route lifted into `src/liveShimRoute.ts` (`registerLiveShimRoute`) so `liveShimRoute.test.ts` exercises the production handler; `seekLiveEdgeBody` WW/UK cases added (fourth `masterUrlContentRef` consumer)
