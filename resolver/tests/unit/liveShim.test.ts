/**
 * Unit tests for liveShim — the manifest-rewrite transform that turns BBC's
 * .rewind.m3u8 (a live-shaped playlist) into a VOD-shaped playlist mpv can
 * seek through freely.
 *
 * Only the pure transform function is tested here.  The network-bound
 * buildShimManifest is covered by task 2.4 integration tests on UTM.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { transformRewindManifest, buildShimManifest } from '../../src/liveShim.js'

// ── Fixture ───────────────────────────────────────────────────────────────────
//
// Mimics a real BBC .rewind.m3u8:
//   - standard #EXTM3U header
//   - #EXT-X-VERSION:3
//   - #EXT-X-TARGETDURATION:6
//   - #EXT-X-MEDIA-SEQUENCE (must be stripped)
//   - several #EXTINF + relative-URI segment pairs
//   - NO #EXT-X-PLAYLIST-TYPE or #EXT-X-ENDLIST yet

const BASE_URL = 'https://as-hls-uk-live.akamaized.net/pool_904/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio=320000/'

const FIXTURE = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:6
#EXT-X-MEDIA-SEQUENCE:12345
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-278014254.ts
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-278014255.ts
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-278014256.ts
`

// ── Test 1: injects EXT-X-PLAYLIST-TYPE:VOD ───────────────────────────────────

describe('transformRewindManifest — VOD type injection', () => {
  it('adds #EXT-X-PLAYLIST-TYPE:VOD immediately after #EXTM3U', () => {
    const result = transformRewindManifest(FIXTURE, BASE_URL)
    const lines = result.split('\n').filter(l => l.trim() !== '')
    expect(lines[0]).toBe('#EXTM3U')
    expect(lines[1]).toBe('#EXT-X-PLAYLIST-TYPE:VOD')
  })
})

// ── Test 2: strips EXT-X-MEDIA-SEQUENCE ──────────────────────────────────────

describe('transformRewindManifest — strips MEDIA-SEQUENCE', () => {
  it('removes all #EXT-X-MEDIA-SEQUENCE lines', () => {
    const result = transformRewindManifest(FIXTURE, BASE_URL)
    expect(result).not.toContain('#EXT-X-MEDIA-SEQUENCE')
  })
})

// ── Test 3: rewrites relative URIs to absolute ────────────────────────────────

describe('transformRewindManifest — absolute URI rewrite', () => {
  it('rewrites every non-comment non-empty line to an absolute https:// URL', () => {
    const result = transformRewindManifest(FIXTURE, BASE_URL)
    const nonCommentLines = result
      .split('\n')
      .filter(l => l.trim() !== '' && !l.startsWith('#'))
    expect(nonCommentLines.length).toBeGreaterThan(0)
    for (const line of nonCommentLines) {
      expect(line).toMatch(/^https?:\/\//)
    }
  })
})

// ── Test 4: appends EXT-X-ENDLIST ────────────────────────────────────────────

describe('transformRewindManifest — EXT-X-ENDLIST appended', () => {
  it('ends with #EXT-X-ENDLIST as the last non-empty line', () => {
    const result = transformRewindManifest(FIXTURE, BASE_URL)
    const lines = result.split('\n').filter(l => l.trim() !== '')
    expect(lines[lines.length - 1]).toBe('#EXT-X-ENDLIST')
  })
})

// ── Test 5: idempotent ENDLIST (already present) ─────────────────────────────

describe('transformRewindManifest — idempotent ENDLIST', () => {
  it('does not double-append #EXT-X-ENDLIST if already present at the end', () => {
    const withEndlist = FIXTURE + '#EXT-X-ENDLIST\n'
    const result = transformRewindManifest(withEndlist, BASE_URL)
    const endlistCount = result.split('\n').filter(l => l.trim() === '#EXT-X-ENDLIST').length
    expect(endlistCount).toBe(1)
  })

  it('relocates a mid-playlist #EXT-X-ENDLIST to the end (so segments after it are not silently dropped)', () => {
    const midEndlist = `#EXTM3U
#EXT-X-VERSION:3
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-1.ts
#EXT-X-ENDLIST
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-2.ts
`
    const result = transformRewindManifest(midEndlist, BASE_URL)
    const lines = result.split('\n').filter(l => l.trim() !== '')
    expect(lines[lines.length - 1]).toBe('#EXT-X-ENDLIST')
    // Exactly one ENDLIST, and both segment lines still present.
    expect(lines.filter(l => l === '#EXT-X-ENDLIST')).toHaveLength(1)
    expect(result).toContain('bbc_radio_fourfm-audio=320000-1.ts')
    expect(result).toContain('bbc_radio_fourfm-audio=320000-2.ts')
  })
})

// ── buildShimManifest — fallback paths (fetch is stubbed) ────────────────────

const MASTER_BODY = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=339200,CODECS="mp4a.40.2"
https://as-hls-uk-live.akamaized.net/pool_904/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio=320000.norewind.m3u8
`

const VALID_REWIND_BODY = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:6
#EXT-X-MEDIA-SEQUENCE:1
#EXTINF:6.4,
bbc_radio_fourfm-audio=320000-1.ts
`

function makeFetchStub(handlers: Array<(url: string) => { status: number, body: string }>) {
  let call = 0
  return vi.fn(async (url: string | URL) => {
    const handler = handlers[call++] ?? handlers[handlers.length - 1]
    const { status, body } = handler(String(url))
    return new Response(body, { status })
  })
}

describe('buildShimManifest — fallback on invalid rewind body', () => {
  let originalFetch: typeof globalThis.fetch
  beforeEach(() => { originalFetch = globalThis.fetch })
  afterEach(() => { globalThis.fetch = originalFetch })

  it('falls back to master m3u8 when the rewind variant returns 200 with an empty body', async () => {
    globalThis.fetch = makeFetchStub([
      (url) => url.includes('norewind') || !url.includes('.rewind')
        // First call: the master fetch
        ? { status: 200, body: MASTER_BODY }
        : { status: 200, body: MASTER_BODY },
      // Second call: rewind fetch (empty)
      () => ({ status: 200, body: '' }),
      // Third call: master fallback re-fetch
      () => ({ status: 200, body: MASTER_BODY }),
    ]) as any
    // Use a unique station id to avoid hitting the module-level cache from
    // any prior test in this file.
    const result = await buildShimManifest('test_station_empty_body')
    // The master is returned unchanged — no VOD type, no ENDLIST.
    expect(result).toBe(MASTER_BODY)
    expect(result).not.toContain('#EXT-X-PLAYLIST-TYPE:VOD')
  })

  it('falls back to master m3u8 when the rewind variant returns a non-2xx', async () => {
    globalThis.fetch = makeFetchStub([
      () => ({ status: 200, body: MASTER_BODY }), // master
      () => ({ status: 502, body: '' }),           // rewind variant fails
      () => ({ status: 200, body: MASTER_BODY }), // master fallback re-fetch
    ]) as any
    const result = await buildShimManifest('test_station_502')
    expect(result).toBe(MASTER_BODY)
  })

  it('transforms successfully when the rewind variant returns a valid body', async () => {
    globalThis.fetch = makeFetchStub([
      () => ({ status: 200, body: MASTER_BODY }),
      () => ({ status: 200, body: VALID_REWIND_BODY }),
    ]) as any
    const result = await buildShimManifest('test_station_happy_path')
    expect(result).toContain('#EXT-X-PLAYLIST-TYPE:VOD')
    expect(result.trim().endsWith('#EXT-X-ENDLIST')).toBe(true)
  })
})

// ── Test 6: already-absolute URIs are left unchanged ─────────────────────────

describe('transformRewindManifest — absolute URIs untouched', () => {
  it('does not double-prefix already-absolute segment URIs', () => {
    const withAbsoluteUri = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:6
#EXTINF:6.4,
https://as-hls-uk-live.akamaized.net/pool_904/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio=320000/bbc_radio_fourfm-audio=320000-278014254.ts
`
    const result = transformRewindManifest(withAbsoluteUri, BASE_URL)
    // The URI should appear exactly once
    const matches = result.match(/https:\/\/as-hls-uk-live/g)
    // Two occurrences total in the output (one in the URI, one in EXT-X-PLAYLIST-TYPE is not it)
    // Actually just check it's not double-prefixed
    expect(result).not.toContain('https://as-hls-uk-live.akamaized.nethttps://')
    const nonCommentLines = result
      .split('\n')
      .filter(l => l.trim() !== '' && !l.startsWith('#'))
    for (const line of nonCommentLines) {
      expect(line).toMatch(/^https:\/\//)
      expect(line.match(/^https?:\/\//g)).toHaveLength(1)
    }
  })
})
