/**
 * mcp-tool-surface: `play_audio` for a brand outside the curated catalog is
 * delegated to the resolver, whose `/resolve/candidates` runs the merged
 * Tier 1 + Tier 3 search and returns the Tier 3 hit instead of refusing the
 * name. (The orchestrator half is in
 * crates/radiobox-orchestrator/tests/mcp_tool_surface_bbc_play_forwards_without_stream_url.rs.)
 *
 * The route runs on the real resolver (`createResolver`) and the real merged
 * search over a populated curated catalog; only the BBC Sounds search scrape
 * (the Tier 3 browser leaf) is stubbed.
 */
import Fastify from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { createResolver } from '../../src/resolver/index.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'

vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn(), searchCandidates: vi.fn() }))

import { searchCandidates } from '../../src/resolver/vpidExtraction.js'

const PAGE = { marker: 'in-process BBC ID session page' }

function buildApp() {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn() }
  const deps = {
    getPage: vi.fn(async () => PAGE as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log,
  }
  const app = Fastify()
  registerResolveRoute(app, { resolver: createResolver(deps as any) })
  return { app, log }
}

function catalogEntry(programme_id: string, title: string): CatalogEntry {
  return {
    programme_id, title, feed_url: `https://podcasts.files.bbci.co.uk/${programme_id}.rss`,
    network_id: 'bbc_radio_four', last_publish_date: '2026-05-01T00:00:00Z', title_phonetic: phoneticEncode(title),
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
  vi.stubGlobal('fetch', vi.fn(async () => new Response('', { status: 404 })))
})

afterEach(() => {
  vi.unstubAllGlobals()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

describe('mcp-tool-surface — play_audio for a non-curated brand', () => {
  // spec: mcp-tool-surface/play-audio-for-a-non-curated-brand-still-resolves-via-tier-3
  it('/resolve/candidates runs the merged Tier 1 + Tier 3 search for a name outside the curated catalog and returns the Tier 3 hit', async () => {
    // The curated catalog is populated, but has no "kitchen cabinet".
    setCatalogCache(new Map([
      ['b006qykl', catalogEntry('b006qykl', 'In Our Time')],
      ['b006qnmr', catalogEntry('b006qnmr', 'Desert Island Discs')],
    ]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b0bkc9n5', title: 'The Kitchen Cabinet', href: '/sounds/play/b0bkc9n5' },
    ])
    const { app, log } = buildApp()

    const res = await app.inject({ method: 'POST', url: '/resolve/candidates', payload: { name: 'the kitchen cabinet' } })

    // Not refused for missing from the catalog: a 200 carrying the Tier 3 pick.
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.query).toBe('the kitchen cabinet')
    expect(body.candidates).toHaveLength(1)
    expect(body.candidates[0]).toMatchObject({
      programme_id: 'b0bkc9n5',
      title: 'The Kitchen Cabinet',
      source: 'tier3',
    })
    // The Tier 3 leg ran on the name...
    expect(vi.mocked(searchCandidates)).toHaveBeenCalledTimes(1)
    expect(vi.mocked(searchCandidates)).toHaveBeenCalledWith(PAGE, 'the kitchen cabinet')
    // ...alongside the Tier 1 catalog leg, merged rather than short-circuited.
    const merged = log.info.mock.calls.find(([, msg]) => msg === 'merged audio search')
    expect(merged).toBeDefined()
    expect(merged![0]).toMatchObject({
      rank_path_pre: 'merged',
      tier1_count: 0,
      tier3_count: 1,
      merged_count: 1,
      short_circuited_tier3: false,
      query: 'the kitchen cabinet',
    })
  })
})
