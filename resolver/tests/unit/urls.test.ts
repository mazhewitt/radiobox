import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  BBC_SOUNDS_SEARCH,
  LIVE_SHIM_ROUTE,
  SHIM_URL_RE,
  liveShimUrl,
  resolverPort,
} from '../../src/urls.js'

afterEach(() => {
  vi.unstubAllEnvs()
})

describe('urls', () => {
  it('resolverPort defaults to 3000', () => {
    vi.stubEnv('PORT', undefined as unknown as string)
    delete process.env.PORT
    expect(resolverPort()).toBe(3000)
  })

  it('resolverPort honours a PORT override', () => {
    vi.stubEnv('PORT', '4123')
    expect(resolverPort()).toBe(4123)
    expect(liveShimUrl('bbc_radio_fourfm')).toBe('http://127.0.0.1:4123/live-shim/bbc_radio_fourfm.m3u8')
  })

  it('liveShimUrl output matches SHIM_URL_RE, with and without a feed query', () => {
    const uk = liveShimUrl('bbc_radio_fourfm')
    const ww = liveShimUrl('bbc_world_service', 'ww')
    expect(uk).toMatch(/\/live-shim\/bbc_radio_fourfm\.m3u8$/)
    expect(ww).toMatch(/\/live-shim\/bbc_world_service\.m3u8\?feed=ww$/)
    expect(SHIM_URL_RE.test(uk)).toBe(true)
    expect(SHIM_URL_RE.test(ww)).toBe(true)
    expect(SHIM_URL_RE.test('https://a.files.bbci.co.uk/live-shim/x.m3u8')).toBe(false)
  })

  it('route path is the fastify pattern for the shim builder', () => {
    expect(LIVE_SHIM_ROUTE).toBe('/live-shim/:stationId.m3u8')
    expect(BBC_SOUNDS_SEARCH).toBe('https://www.bbc.co.uk/sounds/search?q=')
  })
})
