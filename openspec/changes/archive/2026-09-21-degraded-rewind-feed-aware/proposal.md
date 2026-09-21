# Degraded rewind: make the live-shim feed-aware

## Why

Rewind is hard-coded to BBC's UK feed, so a rewind seek while the egress is not
UK-eligible fetches a UK URL and receives 403 — live playback degrades to the
WW feed but rewind simply breaks. The spec records this as a known limitation
and the WW feed is known to serve an equivalent `.rewind.m3u8` (verified
2026-08-06, HTTP 200 with a valid media sequence). Decision 2026-09-21 (Maz):
fix it across all three paths in one change.

## What Changes

- `buildShimManifest(stationId, feed)` derives the master and rewind variant
  from the session's feed; the variant cache is keyed on `(stationId, feed)`.
- The session's feed rides on the shim URL as `?feed=ww`; a bare shim URL is a
  UK session, so every UK URL is byte-identical to today's.
- `masterUrlContentRef` reads that query back, so the auto-swap, the explicit
  `live_edge` swap and the watchdog EOF respawn all return to the feed the
  session was resolved with.
- The feed is read off the current session's URL (`liveFeedOfUrl`), never from
  a fresh readiness check: readiness can flip mid-session, and mixing feeds
  inside one session is the thing to avoid.

No HTTP contract change: no new resolver response field, no new ContentRef
field, and the `/live-shim/:stationId.m3u8` response shape is unchanged.

## Impact

- Affected specs: `live-radio`
- Affected code: `resolver/src/liveShim.ts`, `resolver/src/liveShimReopen.ts`,
  `resolver/src/tiers/tier2MediaSelector.ts`, `resolver/src/index.ts`
