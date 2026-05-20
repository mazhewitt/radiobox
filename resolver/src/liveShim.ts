import { deterministicLiveDashUrl } from './tiers/tier2MediaSelector.js'

// ── Variant URL cache ─────────────────────────────────────────────────────────
//
// Maps stationId → the derived .rewind.m3u8 variant URL.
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

export async function buildShimManifest(stationId: string): Promise<string> {
  const masterUrl = deterministicLiveDashUrl(stationId)

  // ── Step 1: derive the rewind variant URL ──────────────────────────────────

  let rewindVariantUrl: string

  const cached = liveShimCache.get(stationId)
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
    liveShimCache.set(stationId, { variantUrl: rewindVariantUrl })
  }

  // ── Step 2: fetch the .rewind. variant and transform ──────────────────────

  const rewindResp = await fetch(rewindVariantUrl)
  const rewindBody = rewindResp.ok ? await rewindResp.text() : ''
  if (!rewindResp.ok || !looksLikeValidRewindBody(rewindBody)) {
    // Either a non-2xx or BBC returned 200 with truncated/empty content.
    // Clear cache so the next request re-derives, then fall back to master.
    liveShimCache.delete(stationId)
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
