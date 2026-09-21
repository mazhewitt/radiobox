/**
 * Unit tests for the `/live-shim/:stationId.m3u8` Fastify route.
 *
 * Registers the PRODUCTION route (`registerLiveShimRoute` from
 * src/liveShimRoute.ts) on a bare Fastify app, mocks buildShimManifest, and
 * exercises it via fastify.inject() — so a drift in the real handler (e.g.
 * the `?feed=` parse) fails here rather than staying green against a mirror.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

// ── Mock buildShimManifest ────────────────────────────────────────────────────

const buildShimManifest = vi.fn<(stationId: string, feed: 'uk' | 'ww') => Promise<string>>()

vi.mock('../../src/liveShim.js', () => ({
  buildShimManifest: (stationId: string, feed: 'uk' | 'ww') => buildShimManifest(stationId, feed),
}))

beforeEach(() => {
  buildShimManifest.mockReset()
})

// ── Build a Fastify app with just the live-shim route ─────────────────────────

async function buildApp() {
  const { registerLiveShimRoute } = await import('../../src/liveShimRoute.js')
  const app = Fastify()
  registerLiveShimRoute(app)
  await app.ready()
  return app
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe('/live-shim/:stationId.m3u8', () => {
  it('returns 200 with manifest body and HLS content-type on loopback request', async () => {
    buildShimManifest.mockResolvedValueOnce('#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\nhttps://example/seg.ts\n#EXT-X-ENDLIST\n')
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8',
      remoteAddress: '127.0.0.1',
    })
    expect(res.statusCode).toBe(200)
    expect(res.headers['content-type']).toContain('application/vnd.apple.mpegurl')
    expect(res.body).toContain('#EXT-X-PLAYLIST-TYPE:VOD')
    expect(res.body).toContain('#EXT-X-ENDLIST')
    expect(buildShimManifest).toHaveBeenCalledWith('bbc_radio_fourfm', 'uk')
  })

  it('returns 403 for off-loopback requests', async () => {
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8',
      remoteAddress: '10.0.0.5',
    })
    expect(res.statusCode).toBe(403)
    expect(buildShimManifest).not.toHaveBeenCalled()
  })

  it('returns 404 for a stationId with invalid characters', async () => {
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/has-hyphen.m3u8',
      remoteAddress: '127.0.0.1',
    })
    expect(res.statusCode).toBe(404)
    expect(buildShimManifest).not.toHaveBeenCalled()
  })

  it('returns 502 when buildShimManifest throws', async () => {
    buildShimManifest.mockRejectedValueOnce(new Error('master fetch failed'))
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8',
      remoteAddress: '127.0.0.1',
    })
    expect(res.statusCode).toBe(502)
    expect(res.json().error).toContain('master fetch failed')
  })

  // Degraded-mode rewind (.scratch/bbc-vpn-uk-exit-blocked/03 follow-on 1):
  // the session's feed rides on the shim URL as ?feed=ww.
  it('passes feed=ww through to buildShimManifest when the query says ww', async () => {
    buildShimManifest.mockResolvedValueOnce('#EXTM3U\n#EXT-X-ENDLIST\n')
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8?feed=ww',
      remoteAddress: '127.0.0.1',
    })
    expect(res.statusCode).toBe(200)
    expect(buildShimManifest).toHaveBeenCalledWith('bbc_radio_fourfm', 'ww')
  })

  it('passes uk for an unrecognised feed query', async () => {
    buildShimManifest.mockResolvedValueOnce('#EXTM3U\n#EXT-X-ENDLIST\n')
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8?feed=banana',
      remoteAddress: '127.0.0.1',
    })
    expect(res.statusCode).toBe(200)
    expect(buildShimManifest).toHaveBeenCalledWith('bbc_radio_fourfm', 'uk')
  })

  it('accepts ::1 (IPv6 loopback) as a loopback caller', async () => {
    buildShimManifest.mockResolvedValueOnce('#EXTM3U\n#EXT-X-ENDLIST\n')
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: '/live-shim/bbc_radio_fourfm.m3u8',
      remoteAddress: '::1',
    })
    expect(res.statusCode).toBe(200)
  })
})
