/**
 * Unit tests for the `/live-shim/:stationId.m3u8` Fastify route.
 *
 * Pattern mirrors routes.test.ts — build a Fastify app inline with the same
 * handler shape as src/index.ts, mock buildShimManifest, exercise via
 * fastify.inject(). The handler logic is small enough to mirror inline; if it
 * grows, lift the registration into its own function (like registerPlayRoute).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

// ── Mock buildShimManifest ────────────────────────────────────────────────────

const buildShimManifest = vi.fn<(stationId: string) => Promise<string>>()

vi.mock('../../src/liveShim.js', () => ({
  buildShimManifest: (stationId: string) => buildShimManifest(stationId),
}))

beforeEach(() => {
  buildShimManifest.mockReset()
})

// ── Build a Fastify app with just the live-shim route ─────────────────────────

async function buildApp() {
  const { buildShimManifest: importedBuilder } = await import('../../src/liveShim.js')
  const app = Fastify()
  const STATION_ID_RE = /^[a-z0-9_]+$/

  app.get('/live-shim/:stationId.m3u8', async (req, reply) => {
    const ip = req.ip
    if (ip !== '127.0.0.1' && ip !== '::1' && ip !== '::ffff:127.0.0.1') {
      return reply.status(403).send({ error: 'forbidden' })
    }
    const { stationId } = req.params as { stationId: string }
    if (!STATION_ID_RE.test(stationId)) {
      return reply.status(404).send({ error: 'not found' })
    }
    try {
      const manifest = await importedBuilder(stationId)
      return reply
        .status(200)
        .header('Content-Type', 'application/vnd.apple.mpegurl')
        .send(manifest)
    } catch (err: any) {
      return reply.status(502).send({ error: err instanceof Error ? err.message : String(err) })
    }
  })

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
    expect(buildShimManifest).toHaveBeenCalledWith('bbc_radio_fourfm')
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
