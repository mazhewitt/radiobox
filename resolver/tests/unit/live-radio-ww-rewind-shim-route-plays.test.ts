/**
 * A rewind on a session resolved on the international feed (egress not
 * UK-eligible) goes through the REAL `/live-shim/:stationId.m3u8?feed=ww`
 * route and the REAL buildShimManifest. BBC's network is stubbed so that every
 * UK-base URL answers 403 (what a non-UK egress gets) and the WW base answers
 * normally: the rewind must play (200, a VOD-shaped rewind manifest) because
 * the master and the `.rewind.m3u8` variant are both fetched from the WW base.
 */
import { describe, it, expect, afterEach } from 'vitest'
import Fastify from 'fastify'
import { registerLiveShimRoute } from '../../src/liveShimRoute.js'
import { deterministicLiveDashUrl } from '../../src/tiers/tier2MediaSelector.js'

const STATION = 'test_station_ww_rewind_route'
const WW_MASTER_URL = deterministicLiveDashUrl(STATION, 'ww')
const UK_MASTER_URL = deterministicLiveDashUrl(STATION, 'uk')
const WW_VARIANT_DIR = WW_MASTER_URL.replace(/\/[^/]*$/, '')
const WW_NOREWIND = `${WW_VARIANT_DIR}/${STATION}-audio=320000.norewind.m3u8`
const WW_REWIND = `${WW_VARIANT_DIR}/${STATION}-audio=320000.rewind.m3u8`

const WW_MASTER_BODY = `#EXTM3U
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=339200
${WW_NOREWIND}
`
const REWIND_BODY = `#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:6
#EXT-X-MEDIA-SEQUENCE:1
#EXTINF:6.4,
${STATION}-audio=320000-1.ts
`

describe('live-shim route on a WW session (egress not UK-eligible)', () => {
  const originalFetch = globalThis.fetch
  afterEach(() => { globalThis.fetch = originalFetch })

  // spec: live-radio/rewind-works-while-the-egress-is-not-uk-eligible
  it('serves the WW rewind manifest (200, VOD) and never touches the 403ing UK base', async () => {
    expect(WW_MASTER_URL).toContain('/hls/nonuk/')
    const fetched: string[] = []
    globalThis.fetch = (async (input: string | URL) => {
      const url = String(input)
      fetched.push(url)
      if (url === UK_MASTER_URL || url.includes('/hls/uk/')) return new Response('geo-blocked', { status: 403 })
      if (url === WW_MASTER_URL) return new Response(WW_MASTER_BODY, { status: 200 })
      if (url === WW_REWIND) return new Response(REWIND_BODY, { status: 200 })
      return new Response('not found', { status: 404 })
    }) as typeof fetch

    const app = Fastify()
    registerLiveShimRoute(app)
    await app.ready()
    const res = await app.inject({
      method: 'GET',
      url: `/live-shim/${STATION}.m3u8?feed=ww`,
      remoteAddress: '127.0.0.1',
    })
    await app.close()

    expect(res.statusCode).toBe(200)
    expect(fetched).toEqual([WW_MASTER_URL, WW_REWIND])
    expect(res.body).toContain('#EXT-X-PLAYLIST-TYPE:VOD')
    expect(res.body).toContain(`${WW_VARIANT_DIR}/${STATION}-audio=320000-1.ts`)
    expect(res.body.trimEnd().endsWith('#EXT-X-ENDLIST')).toBe(true)
  })
})
