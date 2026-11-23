/**
 * content-resolution: a downstream playlist failure does not re-select a
 * different child.
 *
 * Through the real cascade and the real brand→episode JSON lookup: when
 * `episodes/last.json` names a playable child but that child's
 * `playlist.json` is a non-200 or carries a null `defaultAvailableVersion`,
 * the resolver must not request `children.json`, and must fall through to
 * browser VPID extraction for the brand href.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { resolveOnDemand as tier2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as browserOnDemand } from '../../src/resolver/vpidExtraction.js'
import { createResolver } from '../../src/resolver/index.js'

const BRAND_PID = 'b006qptc'
const CHILD_PID = 'm002zhnx'
const BASE = 'https://www.bbc.co.uk'
const FUTURE = new Date(Date.now() + 30 * 86_400_000).toISOString()

const lastJsonPlayable = {
  broadcasts: [{
    programme: {
      type: 'episode',
      pid: CHILD_PID,
      display_titles: { title: 'The World at One', subtitle: 'Today' },
      available_until: FUTURE,
      is_available_mediaset_pc_sd: true,
    },
  }],
}

function indexEntry(pid: string, title: string): ProgrammesIndexEntry {
  return {
    programme_id: pid,
    title,
    kind: 'brand',
    network_id: 'radio4',
    first_broadcast_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

let fetchStub: ReturnType<typeof vi.spyOn>
let requested: string[]

function routeFetch(playlist: () => Response) {
  requested = []
  fetchStub = vi.spyOn(global, 'fetch').mockImplementation(async (input: any) => {
    const url = typeof input === 'string' ? input : (input.url ?? String(input))
    requested.push(url)
    if (url === `${BASE}/programmes/${BRAND_PID}/episodes/last.json`) {
      return new Response(JSON.stringify(lastJsonPlayable), { status: 200 })
    }
    if (url === `${BASE}/programmes/${CHILD_PID}/playlist.json`) return playlist()
    // children.json, RSS probes and anything else: a recorded 404.
    return new Response('', { status: 404 })
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map([[BRAND_PID, indexEntry(BRAND_PID, 'The World at One')]]))
})

afterEach(() => {
  fetchStub.mockRestore()
  setProgrammesIndex(new Map())
})

function buildResolver() {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn() }
  const deps = {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'uk_ok' }) as any),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    log,
  }
  return { resolver: createResolver(deps as any), log }
}

function inTurn<T>(log: unknown, fn: () => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    runWithTurnId('test-turn', 'self', log as any, () => { fn().then(resolve, reject) })
  })
}

const playlistFailures: { label: string; playlist: () => Response }[] = [
  { label: 'a non-200 response', playlist: () => new Response('', { status: 404 }) },
  {
    label: 'a null defaultAvailableVersion',
    playlist: () => new Response(JSON.stringify({ statsObject: {}, defaultAvailableVersion: null, allAvailableVersions: [] }), { status: 200 }),
  },
]

describe('content-resolution: a downstream playlist failure does not re-select a different child', () => {
  for (const failure of playlistFailures) {
    // spec: content-resolution/a-downstream-playlist-failure-does-not-re-select-a-different-child
    it(`playlist.json with ${failure.label} skips children.json and falls through to browser VPID extraction`, async () => {
      routeFetch(failure.playlist)
      vi.mocked(browserOnDemand).mockResolvedValue({ vpid: 'p0browser', title: 'The World at One', id: BRAND_PID } as any)
      vi.mocked(tier2OnDemand).mockResolvedValue({
        tier: 'tier2',
        title: 'The World at One',
        stream_url: 'https://example.invalid/wato.m3u8',
        programme_id: null,
        vpid: 'p0browser',
        expires_at: null,
      } as any)

      const { resolver, log } = buildResolver()
      const resolved = await inTurn(log, () =>
        resolver.resolveContent({ kind: 'audio_search', name: 'the world at one' } as any))

      // WHEN: last.json named the playable child, and its playlist.json was fetched.
      expect(requested).toContain(`${BASE}/programmes/${BRAND_PID}/episodes/last.json`)
      expect(requested).toContain(`${BASE}/programmes/${CHILD_PID}/playlist.json`)
      // THEN: children.json is never requested.
      expect(requested.filter(u => u.endsWith('/children.json'))).toEqual([])
      // AND: the brand href falls through to browser VPID extraction.
      expect(browserOnDemand).toHaveBeenCalledTimes(1)
      expect(vi.mocked(browserOnDemand).mock.calls[0][1]).toMatchObject({ href: `/sounds/brand/${BRAND_PID}` })
      expect(tier2OnDemand).toHaveBeenCalledWith('p0browser', 'The World at One')
      expect(resolved.stream_url).toBe('https://example.invalid/wato.m3u8')
    })
  }
})
