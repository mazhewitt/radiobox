import { deterministicLiveDashUrl, type LiveFeed } from './tiers/tier2MediaSelector.js'
import type { ContentRef } from './playback.js'
import { SHIM_URL_RE } from './urls.js'

// ── Variant URL cache ─────────────────────────────────────────────────────────
//
// Maps `<stationId>:<feed>` → the derived .rewind.m3u8 variant URL. The feed
// is part of the key because the UK and WW bases publish different variant
// URLs for the same station; sharing one entry would serve a UK variant to a
// degraded session (403) or, worse, a WW variant to a UK one (silent
// rights-restricted substitution).
// Process-lifetime only, no TTL.  Cleared on non-2xx so a transient BBC blip
// doesn't permanently poison the entry for a station.

interface CacheEntry {
  variantUrl: string
}

const liveShimCache = new Map<string, CacheEntry>()

// ── transformRewindManifest ───────────────────────────────────────────────────
//
// Pure function — no network I/O, safe to unit-test in isolation.
//
// Assumes live-shaped HLS input (a BBC .rewind.m3u8 specifically). The
// MEDIA-SEQUENCE strip would corrupt a genuine VOD playlist; don't reuse this
// transform for non-live input.
//
// Takes the body of a BBC .rewind.m3u8 and the base URL of the variant
// (everything up to and including the trailing slash before the filename).
//
// Transforms:
//   1. Injects #EXT-X-PLAYLIST-TYPE:VOD immediately after the #EXTM3U line.
//   2. Strips any #EXT-X-MEDIA-SEQUENCE:... lines.
//   3. Strips any existing #EXT-X-ENDLIST lines (mid-playlist or end).
//   4. Rewrites relative segment URIs to absolute using variantBaseUrl.
//   5. Appends a single #EXT-X-ENDLIST as the final non-empty line.

export function transformRewindManifest(body: string, variantBaseUrl: string): string {
  const lines = body.split('\n')
  const out: string[] = []

  let vodTypeInjected = false

  for (const raw of lines) {
    const line = raw.trimEnd()

    // Skip directives we re-emit ourselves at the end (ENDLIST) or that confuse
    // mpv when combined with the VOD lie (MEDIA-SEQUENCE).
    if (line.startsWith('#EXT-X-MEDIA-SEQUENCE:')) continue
    if (line === '#EXT-X-ENDLIST') continue

    out.push(line)

    // Inject VOD type immediately after #EXTM3U
    if (!vodTypeInjected && line === '#EXTM3U') {
      out.push('#EXT-X-PLAYLIST-TYPE:VOD')
      vodTypeInjected = true
    }
  }

  // Rewrite relative URIs to absolute
  const rewritten = out.map(line => {
    if (line === '' || line.startsWith('#')) return line
    if (line.startsWith('http://') || line.startsWith('https://')) return line
    return variantBaseUrl + line
  })

  // Trim trailing empty lines, then append a single ENDLIST as the last line.
  while (rewritten.length > 0 && rewritten[rewritten.length - 1] === '') {
    rewritten.pop()
  }
  rewritten.push('#EXT-X-ENDLIST')

  return rewritten.join('\n')
}

// Quick structural validator for a rewind-variant body before we trust the
// transform's output. BBC has occasionally returned 200 with truncated or
// empty bodies during gluetun blips; without this check we'd hand mpv an
// invalid playlist instead of falling back to the master.
function looksLikeValidRewindBody(body: string): boolean {
  if (!body.includes('#EXTM3U')) return false
  if (!body.includes('#EXTINF')) return false
  return true
}

// ── buildShimManifest ─────────────────────────────────────────────────────────
//
// Fetches the master m3u8 for a station, derives the .rewind. variant URL,
// fetches and transforms that variant, and returns the rewritten manifest body.
//
// Fallback (serve master as-is) when:
//   - .norewind. is not present in the variant URL (not a BBC live-HLS station)
//   - the .rewind. variant returns a non-2xx response

export async function buildShimManifest(stationId: string, feed: LiveFeed = 'uk'): Promise<string> {
  const masterUrl = deterministicLiveDashUrl(stationId, feed)
  const cacheKey = `${stationId}:${feed}`

  // ── Step 1: derive the rewind variant URL ──────────────────────────────────

  let rewindVariantUrl: string

  const cached = liveShimCache.get(cacheKey)
  if (cached) {
    rewindVariantUrl = cached.variantUrl
  } else {
    const masterResp = await fetch(masterUrl)
    if (!masterResp.ok) {
      throw new Error(`Master m3u8 fetch failed for ${stationId}: HTTP ${masterResp.status}`)
    }
    const masterBody = await masterResp.text()

    // Find variant URL: first non-comment, non-empty line after #EXT-X-STREAM-INF
    const masterLines = masterBody.split('\n').map(l => l.trimEnd())
    let variantUrl: string | null = null
    let nextIsVariant = false
    for (const line of masterLines) {
      if (nextIsVariant) {
        if (line !== '' && !line.startsWith('#')) {
          variantUrl = line
          break
        }
        nextIsVariant = false
      }
      if (line.startsWith('#EXT-X-STREAM-INF')) {
        nextIsVariant = true
      }
    }

    if (!variantUrl || !variantUrl.includes('.norewind.')) {
      // Not a standard BBC live-HLS master — serve master as-is (fallback)
      return masterBody
    }

    rewindVariantUrl = variantUrl.replace('.norewind.', '.rewind.')
    liveShimCache.set(cacheKey, { variantUrl: rewindVariantUrl })
  }

  // ── Step 2: fetch the .rewind. variant and transform ──────────────────────

  const rewindResp = await fetch(rewindVariantUrl)
  const rewindBody = rewindResp.ok ? await rewindResp.text() : ''
  if (!rewindResp.ok || !looksLikeValidRewindBody(rewindBody)) {
    // Either a non-2xx or BBC returned 200 with truncated/empty content.
    // Clear cache so the next request re-derives, then fall back to master.
    liveShimCache.delete(cacheKey)
    const fallbackResp = await fetch(masterUrl)
    if (!fallbackResp.ok) {
      throw new Error(`Master m3u8 fallback fetch failed for ${stationId}: HTTP ${fallbackResp.status}`)
    }
    return fallbackResp.text()
  }

  // Derive variantBaseUrl: strip the filename from the variant URL
  // e.g. https://host/path/to/bbc_radio_fourfm.rewind.m3u8
  //    → https://host/path/to/
  const lastSlash = rewindVariantUrl.lastIndexOf('/')
  const variantBaseUrl = rewindVariantUrl.slice(0, lastSlash + 1)

  return transformRewindManifest(rewindBody, variantBaseUrl)
}

// ── Live-shim URL identity + reopen threshold ─────────────────────────────────
//
// Moved verbatim from playback.ts (decompose-oversized-source-files). The
// reopen/swap bodies that consume these live in ./liveShimReopen.ts.

/**
 * How many seconds before the shim snapshot's EOF the proactive reopen fires.
 * Default 45s; override via RADIOBOX_LIVE_SHIM_REOPEN_S.
 */
export const REOPEN_THRESHOLD_S: number = (() => {
  const raw = process.env.RADIOBOX_LIVE_SHIM_REOPEN_S
  const n = raw ? parseInt(raw, 10) : 45
  return Number.isFinite(n) && n > 0 ? n : 45
})()

/** Smallest end zone a short rewind's shim gets (see {@link liveShimEndZoneS}). */
export const SHORT_REWIND_MIN_END_ZONE_S = 5

/**
 * The end zone of a shim placed `placedS` seconds before its snapshot's end:
 * the auto-swap fires once `(duration - time-pos)` is under it. A placement of
 * 4 × {@link REOPEN_THRESHOLD_S} or more keeps the full threshold; a shorter one
 * shrinks it to a quarter of the placement (at least 5 s), so a short rewind
 * plays its rewound audio instead of swapping straight back to live on
 * placement (live-rewind-lands-on-target). Unknown placement → the threshold.
 */
export function liveShimEndZoneS(placedS: number | null): number {
  if (placedS === null) return REOPEN_THRESHOLD_S
  return Math.min(REOPEN_THRESHOLD_S, Math.max(SHORT_REWIND_MIN_END_ZONE_S, Math.floor(placedS / 4)))
}

// ── Shim → master URL auto-swap (D9: two-mode shim) ───────────────────────────
//
// When mpv plays the shim URL after a rewind and the user listens forward to
// the snapshot's edge, they've caught up to wall-clock live. We swap mpv from
// the shim URL to BBC's master live URL so the session continues uninterrupted
// at live without hitting EOF. The same machinery handles the explicit
// `live_edge` mode in /seek and the watchdog EOF retry path.

export type LiveShimReopenReason = 'auto_swap' | 'live_edge' | 'watchdog_eof_retry'

// True when the contentRef is the local shim URL (rewound playback). The shim
// URL is `http://127.0.0.1:<port>/live-shim/<station>.m3u8`; the master live
// URL is BBC's Akamai URL. Both the loopback-origin anchor and the path
// fragment must match — a URL with `/live-shim/` in its path but a non-loopback
// origin is rejected (defends against a future external-source contentRef that
// happens to share the path segment).
export function isLiveShimUrl(contentRef: ContentRef | null): boolean {
  if (!contentRef) return false
  return SHIM_URL_RE.test(contentRef.url)
}

// Build a contentRef for BBC's master live URL from a shim-URL contentRef.
// Used by the auto-swap and the live_edge mode to restart mpv on the master.
// The session's feed rides on the shim URL as `?feed=ww` (see
// swapMasterToShimAndSeekBody); a bare shim URL is a UK session, so the
// healthy path keeps producing exactly the URLs it always did. Anything other
// than the literal `ww` is read as uk — a WW leak into a UK session would be
// inaudible (the WW feed silently substitutes rights-restricted content).
export function masterUrlContentRef(shimRef: ContentRef): ContentRef | null {
  const stationId = shimRef.stationId
  if (!stationId) return null
  const feed: LiveFeed = /[?&]feed=ww(?:&|$)/.test(shimRef.url) ? 'ww' : 'uk'
  return {
    ...shimRef,
    url: deterministicLiveDashUrl(stationId, feed),
  }
}
