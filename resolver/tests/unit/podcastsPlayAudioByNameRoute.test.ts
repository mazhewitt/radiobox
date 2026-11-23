/**
 * POST /play with `{ kind: "audio", name }` composed end to end through the
 * REAL route, the REAL resolver cascade and the REAL merged search: only the
 * edges are stubbed (Tier 3 browser search, the Tier 1 RSS fetch, mpv
 * playback). The directory catalog is seeded with `setCatalogCache`, so the
 * Tier 1 short-circuit and the empty-merged-set 404 are exercised by the code
 * that ships, offline, instead of only by the live integration suite.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'playing',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
  })),
  pausePlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  getState: vi.fn(),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

// Tier 3 browser search: nothing found (and never reached on a short-circuit).
vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

import { registerPlayRoute } from '../../src/playRoute.js'
import { createResolver } from '../../src/resolver/index.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
import { startPlayback, getState } from '../../src/playback.js'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { startTestServer } from '../helpers/server.js'

const IN_OUR_TIME_PID = 'b006qykl'

function seedCatalog(): void {
  setCatalogCache(new Map([[IN_OUR_TIME_PID, {
    programme_id: IN_OUR_TIME_PID,
    title: 'In Our Time',
    feed_url: `https://podcasts.files.bbci.co.uk/${IN_OUR_TIME_PID}.rss`,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode('In Our Time'),
  }]]))
  setProgrammesIndex(new Map())
}

async function makeServer() {
  const infoLines: Record<string, unknown>[] = []
  const readiness = { connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }
  const resolver = createResolver({
    getPage: async () => ({}) as any,
    getBrowserStatus: () => ({ state: 'ready' }),
    resolveStationId: () => null,
    getVpnReadiness: async () => readiness,
    getLiveFeedDecision: async () => decideLiveFeed(readiness, null, 0, Date.now()),
    getCookieHeader: async () => undefined,
    log: {
      info: (fields: object) => { infoLines.push(JSON.parse(JSON.stringify(fields))) },
      warn: () => {},
    },
  })
  const app = Fastify()
  registerPlayRoute(app, { resolver })
  const server = await startTestServer(app)
  return { server, infoLines }
}

async function postPlay(baseUrl: string, name: string) {
  return fetch(`${baseUrl}/play`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ kind: 'audio', name }),
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  seedCatalog()
  // The first-playing gate needs advancing mediaTime.
  let t = 0
  vi.mocked(getState).mockImplementation(() => ({
    state: 'playing' as const,
    title: 'In Our Time — Latest',
    source: 'tier1',
    mediaTime: t += 1,
    startedAt: new Date().toISOString(),
  }) as any)
  vi.mocked(resolvePodcast).mockResolvedValue({
    tier: 'tier1',
    title: 'In Our Time — Latest',
    stream_url: 'https://podcasts.files.bbci.co.uk/iot.mp3',
    programme_id: IN_OUR_TIME_PID,
    vpid: null,
    expires_at: null,
  })
})

describe('POST /play { kind: "audio" } through the real resolver', () => {
  // spec: podcasts/play-directory-listed-brand-via-tier-1-short-circuit
  it('plays a directory-listed brand via the Tier 1 short-circuit and logs rank_path_pre catalog_short_circuit', async () => {
    const { server, infoLines } = await makeServer()
    try {
      const response = await postPlay(server.baseUrl, 'in our time')

      expect(response.status).toBe(200)
      const body = await response.json()
      expect(body).toMatchObject({ source: 'tier1', state: 'playing' })
      expect(resolvePodcast).toHaveBeenCalledWith(IN_OUR_TIME_PID, 'In Our Time', undefined)
      expect(startPlayback).toHaveBeenCalledTimes(1)
      const searchLine = infoLines.find(l => 'rank_path_pre' in l)
      expect(searchLine).toMatchObject({ rank_path_pre: 'catalog_short_circuit', query: 'in our time' })
    } finally {
      await server.close()
    }
  })

  // spec: podcasts/unknown-audio-name-returns-404
  it('returns 404 unknown_entity for an unknown audio name and plays nothing', async () => {
    const { server } = await makeServer()
    try {
      const response = await postPlay(server.baseUrl, 'nonexistent-show-12345')

      expect(response.status).toBe(404)
      const body = await response.json()
      expect(body.error.kind).toBe('unknown_entity')
      expect(startPlayback).not.toHaveBeenCalled()
    } finally {
      await server.close()
    }
  })
})
