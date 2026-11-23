/**
 * The chosen-candidate bodies (`POST /resolve/chosen`, `POST /play/chosen`)
 * accept the WHOLE candidate the orchestrator echoes back — including the
 * `phonetic` flag — and that flag has no effect on what is resolved or played.
 *
 * Both routes run on the real resolver cascade (`createResolver`); only the
 * network-facing tier modules and the playback process are stubbed. So a
 * `phonetic: true` body and a `phonetic: false` body reaching different tier
 * calls, or different responses, would show up here.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { createResolver } from '../../src/resolver/index.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
import { startTestServer } from '../helpers/server.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/brandEpisode.js', () => ({
  resolveBrandEpisodeVpid: vi.fn(),
}))

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'playing',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: '2026-05-20T00:00:00Z',
  })),
  getState: vi.fn(),
  pausePlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
}))

vi.mock('../../src/schedules.js', () => ({
  fetchSchedule: vi.fn(),
}))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { startPlayback, getState } from '../../src/playback.js'

function buildResolver() {
  const readiness = { connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }
  return createResolver({
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => readiness),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    getLiveFeedDecision: vi.fn(async () => decideLiveFeed(readiness, null, 0, Date.now())),
  } as any)
}

async function makeServer() {
  const app = Fastify()
  const resolver = buildResolver()
  const resolveContent = vi.spyOn(resolver, 'resolveContent')
  registerResolveRoute(app, { resolver })
  registerPlayRoute(app, { resolver })
  return { ...(await startTestServer(app)), resolveContent }
}

async function post(baseUrl: string, path: string, body: object) {
  const response = await fetch(`${baseUrl}${path}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  })
  return { status: response.status, body: await response.json() as any }
}

const TIER1_CANDIDATE = {
  programme_id: 'b006qykl',
  title: 'In Our Time',
  href: '/sounds/brand/b006qykl',
  source: 'tier1',
  score: 0.42,
}

const TIER3_CANDIDATE = {
  programme_id: 'm0028y0m',
  title: 'Desert Island Discs',
  href: '/sounds/play/m0028y0m',
  source: 'tier3',
  score: 0.42,
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.mocked(resolvePodcast).mockImplementation(async () => ({
    tier: 'tier1',
    title: 'In Our Time: Episode',
    stream_url: 'https://podcasts.files.bbci.co.uk/iot.mp3',
    programme_id: 'b006qykl',
    vpid: null,
    expires_at: null,
  }) as any)
  vi.mocked(vpidExtract).mockImplementation(async () => ({
    title: 'Desert Island Discs',
    id: 'm0028y0m',
    vpid: 'b01b8xkp',
    url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
  }) as any)
  vi.mocked(t2OnDemand).mockImplementation(async () => ({
    tier: 'tier3',
    title: 'Desert Island Discs',
    stream_url: 'https://example.invalid/did.m3u8',
    programme_id: null,
    vpid: 'b01b8xkp',
    expires_at: '2026-05-30T00:00:00Z',
  }) as any)
  // First-playing gate needs advancing mediaTime.
  let t = 0
  vi.mocked(getState).mockImplementation(() => ({
    state: 'playing',
    title: 'x',
    source: 'tier1',
    mediaTime: t += 1,
    startedAt: '2026-05-20T00:00:00Z',
  }) as any)
})

describe('chosen-candidate bodies accept and ignore `phonetic`', () => {
  for (const path of ['/resolve/chosen', '/play/chosen']) {
    for (const candidate of [TIER1_CANDIDATE, TIER3_CANDIDATE]) {
      // spec: content-resolution/a-candidate-echoed-back-to-the-resolver-is-accepted-whole
      it(`${path} accepts a whole ${candidate.source} candidate with phonetic:true and resolves it exactly as phonetic:false`, async () => {
        const server = await makeServer()
        try {
          const withTrue = await post(server.baseUrl, path, { ...candidate, phonetic: true })
          // Accepted whole: the body validator neither rejects `phonetic` nor
          // strips it (Fastify's Ajv drops undeclared properties silently).
          expect(server.resolveContent).toHaveBeenCalledTimes(1)
          expect(server.resolveContent.mock.calls[0][0]).toEqual({
            kind: 'audio_candidate',
            candidate: { ...candidate, phonetic: true },
          })
          server.resolveContent.mockClear()
          const tier1ArgsTrue = vi.mocked(resolvePodcast).mock.calls.slice()
          const tier2ArgsTrue = vi.mocked(t2OnDemand).mock.calls.slice()
          const playArgsTrue = vi.mocked(startPlayback).mock.calls.slice()
          vi.mocked(resolvePodcast).mockClear()
          vi.mocked(t2OnDemand).mockClear()
          vi.mocked(startPlayback).mockClear()

          const withFalse = await post(server.baseUrl, path, { ...candidate, phonetic: false })

          // Accepted whole: not a 400 for an unknown property.
          expect(withTrue.status).toBe(200)
          expect(withFalse.status).toBe(200)
          // Ignored: same response, same downstream tier/playback calls.
          expect(withTrue.body).toEqual(withFalse.body)
          const expectedUrl = candidate.source === 'tier1'
            ? 'https://podcasts.files.bbci.co.uk/iot.mp3'
            : 'https://example.invalid/did.m3u8'
          if (path === '/resolve/chosen') expect(withTrue.body.stream_url).toBe(expectedUrl)
          expect(tier1ArgsTrue).toEqual(vi.mocked(resolvePodcast).mock.calls)
          expect(tier2ArgsTrue).toEqual(vi.mocked(t2OnDemand).mock.calls)
          expect(playArgsTrue).toEqual(vi.mocked(startPlayback).mock.calls)
          expect(tier1ArgsTrue.length + tier2ArgsTrue.length).toBeGreaterThan(0)
          if (path === '/play/chosen') {
            expect(playArgsTrue.length).toBe(1)
            expect(JSON.stringify(playArgsTrue[0])).toContain(expectedUrl)
          }
        } finally {
          await server.close()
        }
      })
    }
  }
})
