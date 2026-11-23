/**
 * Route-level proofs for the content-resolution-service `/resolve*` surface:
 * `POST /resolve/candidates` on an unknown entity, `POST /resolve/chosen` for a
 * tier1 and a tier3 candidate, and the debug-only `POST /resolve` for live
 * radio.
 *
 * The routes run on the real resolver cascade (`createResolver`), the real
 * merged search (catalog, programmes index, RSS brand probe), the real tier1
 * RSS tier and the real on-demand MediaSelector tier, all against a stubbed
 * `fetch`. Only the browser-facing leaves (the BBC Sounds search scrape, the
 * play-page vpid extraction, the brand JSON lookup) and live MediaSelector are
 * stubbed.
 */
import Fastify from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { createResolver } from '../../src/resolver/index.js'
import { resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'

vi.mock('../../src/tiers/tier2MediaSelector.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tiers/tier2MediaSelector.js')>()),
  resolveLiveRadio: vi.fn(),
}))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn(), searchCandidates: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolveLiveRadio as t2Live } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract, searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'

const PAGE = { marker: 'in-process BBC ID session page' }

function buildApp() {
  const readiness = { connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }
  const deps = {
    getPage: vi.fn(async () => PAGE as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn((n: string) => (n === 'radio4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => readiness),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
  const resolver = createResolver(deps as any)
  const app = Fastify()
  registerResolveRoute(app, { resolver })
  return { app, resolver, deps }
}

const RSS = `<?xml version="1.0"?>
<rss><channel>
  <item><title>Newest</title><guid>urn:bbc:podcast:m0000002</guid>
    <enclosure url="https://podcasts.files.bbci.co.uk/newest.mp3" type="audio/mpeg"/></item>
  <item><title>Older</title><guid>urn:bbc:podcast:m0000001</guid>
    <enclosure url="https://podcasts.files.bbci.co.uk/older.mp3" type="audio/mpeg"/></item>
</channel></rss>`

function catalogEntry(programme_id: string, title: string): CatalogEntry {
  return {
    programme_id, title, feed_url: `https://podcasts.files.bbci.co.uk/${programme_id}.rss`,
    network_id: 'bbc_radio_four', last_publish_date: '2026-05-01T00:00:00Z', title_phonetic: phoneticEncode(title),
  }
}

function indexEntry(programme_id: string, title: string): ProgrammesIndexEntry {
  return {
    programme_id, title, kind: 'brand', network_id: 'bbc_radio_four',
    first_broadcast_date: '2001-01-01', title_phonetic: phoneticEncode(title),
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  resetFeedCacheForTests()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
  vi.stubGlobal('fetch', vi.fn(async () => new Response(RSS, { status: 200 })))
})

afterEach(() => {
  vi.unstubAllGlobals()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

describe('content-resolution-service /resolve* routes', () => {
  // spec: content-resolution-service/unknown-entity-on-the-candidate-path-does-not-fall-back
  it('/resolve/candidates for an unknown entity is 200 with an empty candidates array and attempts no tier fallback', async () => {
    // Real catalog and programmes index, populated but holding nothing like
    // the query; the Tier 3 browser search (the scrape leaf) finds nothing.
    setCatalogCache(new Map([
      ['b006qykl', catalogEntry('b006qykl', 'In Our Time')],
      ['p02nrss1', catalogEntry('p02nrss1', 'More or Less')],
    ]))
    setProgrammesIndex(new Map([['b006qjxt', indexEntry('b006qjxt', 'Desert Island Discs')]]))
    vi.mocked(searchCandidates).mockResolvedValue([])
    const { app } = buildApp()

    const res = await app.inject({ method: 'POST', url: '/resolve/candidates', payload: { name: 'Zzyzx Nothing Show' } })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ query: 'Zzyzx Nothing Show', candidates: [] })
    // The Tier 3 search ran exactly once, on the session page, and was not
    // retried; no RSS brand probe or feed fetch followed; no resolution tier
    // was tried as a fallback.
    expect(vi.mocked(searchCandidates)).toHaveBeenCalledTimes(1)
    expect(vi.mocked(searchCandidates)).toHaveBeenCalledWith(PAGE, 'Zzyzx Nothing Show')
    expect(vi.mocked(fetch)).not.toHaveBeenCalled()
    expect(vi.mocked(t2Live)).not.toHaveBeenCalled()
    expect(vi.mocked(vpidExtract)).not.toHaveBeenCalled()
    expect(vi.mocked(resolveBrandEpisodeVpid)).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/chosen-candidate-resolves-to-a-stream-url
  it('/resolve/chosen resolves a tier1 candidate to the latest RSS enclosure URL with every response field', async () => {
    const { app } = buildApp()

    const res = await app.inject({
      method: 'POST', url: '/resolve/chosen',
      payload: { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl', source: 'tier1', score: 0.9 },
    })

    expect(res.statusCode).toBe(200)
    const body = res.json()
    for (const key of ['tier', 'title', 'stream_url', 'programme_id', 'vpid', 'expires_at']) expect(body).toHaveProperty(key)
    expect(body.tier).toBe('tier1')
    expect(body.title).toBe('In Our Time — Newest')
    expect(body.stream_url).toBe('https://podcasts.files.bbci.co.uk/newest.mp3')
    expect(body.programme_id).toBe('b006qykl')
    expect(String(vi.mocked(fetch).mock.calls[0][0])).toContain('b006qykl')
  })

  // spec: content-resolution-service/chosen-candidate-resolves-to-a-stream-url
  it('/resolve/chosen resolves a tier3 candidate to the MediaSelector HLS URL via the in-process session', async () => {
    vi.mocked(vpidExtract).mockResolvedValue({
      title: 'Desert Island Discs', id: 'm0028y0m', vpid: 'b01b8xkp', url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    } as any)
    // The real on-demand MediaSelector tier runs against this payload: a DASH
    // connection comes first, the HLS one second, so only HLS selection lands
    // on the HLS href.
    const mediaSelectorPayload = {
      media: [{ connection: [
        { href: 'https://vod.akamaized.net/did/manifest.mpd', transferFormat: 'dash', protocol: 'https', supplier: 'mf_akamai' },
        { href: 'https://vod.akamaized.net/did/master.m3u8', transferFormat: 'hls', protocol: 'https', supplier: 'mf_akamai' },
      ] }],
    }
    vi.mocked(fetch).mockImplementation(async (input) => String(input).includes('/mediaselector/')
      ? new Response(JSON.stringify(mediaSelectorPayload), { status: 200 })
      : new Response('unexpected', { status: 500 }))
    const { app } = buildApp()
    const candidate = { programme_id: 'm0028y0m', title: 'Desert Island Discs', href: '/sounds/play/m0028y0m', source: 'tier3' }

    const res = await app.inject({ method: 'POST', url: '/resolve/chosen', payload: candidate })

    expect(res.statusCode).toBe(200)
    const body = res.json()
    for (const key of ['tier', 'title', 'stream_url', 'programme_id', 'vpid', 'expires_at']) expect(body).toHaveProperty(key)
    expect(body.tier).toBe('tier3')
    expect(body.title).toBe('Desert Island Discs')
    expect(body.stream_url).toBe('https://vod.akamaized.net/did/master.m3u8')
    expect(body.programme_id).toBe('m0028y0m')
    expect(body.vpid).toBe('b01b8xkp')
    expect(body.expires_at).toBeNull()
    // The vpid came from the in-process browser session, and MediaSelector was
    // asked (once) for exactly that vpid.
    expect(vi.mocked(vpidExtract)).toHaveBeenCalledWith(PAGE, expect.objectContaining(candidate))
    expect(vi.mocked(fetch)).toHaveBeenCalledTimes(1)
    expect(String(vi.mocked(fetch).mock.calls[0][0])).toContain('/mediaselector/')
    expect(String(vi.mocked(fetch).mock.calls[0][0])).toContain('urn:bbc:pips:pid:b01b8xkp/')
  })

  // spec: content-resolution-service/resolve-still-returns-a-url-when-called-directly
  it('/resolve called directly for live_radio radio4 returns 200 with tier, title and the cascade stream_url byte-for-byte', async () => {
    const url = 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/nonuk/pc_hd_abr_v2/aks/bbc_radio_fourfm.mpd?x=1&y=%20'
    vi.mocked(t2Live).mockResolvedValue({
      tier: 'tier2', title: 'BBC Radio 4', stream_url: url, programme_id: null, vpid: null, expires_at: null,
    } as any)
    const { app, resolver } = buildApp()

    const res = await app.inject({
      method: 'POST', url: '/resolve',
      headers: { 'content-type': 'application/json' },
      payload: '{"kind":"live_radio","name":"radio4"}',
    })

    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.tier).toBe('tier2')
    expect(body.title).toBe('BBC Radio 4')
    expect(body.stream_url).toBe(url)
    expect(vi.mocked(t2Live).mock.calls[0][0]).toBe('bbc_radio_fourfm')
    // Debug parity: same URL as the resolver cascade produces for the same input.
    const direct = await resolver.resolveContent({ kind: 'live_radio', name: 'radio4' })
    expect(body.stream_url).toBe(direct.stream_url)
  })
})
