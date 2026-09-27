/**
 * Characterisation of every route's error mapping (architecture-debt-survey
 * 08, seam R3). Each route is driven with every error class it can raise and
 * the status, raw body, browser-recovery exit and error-level log lines are
 * pinned in a snapshot recorded BEFORE the error mapping was centralised, so
 * the move to a Fastify error handler cannot shift a single byte.
 */
import Fastify, { type FastifyInstance } from 'fastify'
import { Writable } from 'node:stream'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { startTestServer, type TestServer } from '../helpers/server.js'
import { ResolverError } from '../../src/types.js'

const h = vi.hoisted(() => ({
  err: undefined as unknown,
  emptyCandidates: false,
  pageOk: false,
  fail(): never { throw h.err },
}))

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage: vi.fn(async () => (h.pageOk ? {} : h.fail())),
  scheduleBrowserRecoveryExit: vi.fn(),
}))
vi.mock('../../src/auth.js', () => ({ handleLoginRedirect: vi.fn(async () => false) }))
vi.mock('../../src/navigation.js', () => ({ gotoDomContentLoaded: vi.fn(async () => h.fail()) }))
vi.mock('../../src/resolver/vpidExtraction.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/resolver/vpidExtraction.js')>()),
  searchCandidates: vi.fn(async () => (h.emptyCandidates ? [] : [{ programme_id: 'p', title: 't', href: 'h' }])),
  resolveOnDemand: vi.fn(async () => h.fail()),
}))
vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async () => h.fail()),
  pausePlayback: vi.fn(async () => h.fail()),
  unpausePlayback: vi.fn(async () => h.fail()),
  stopPlayback: vi.fn(async () => h.fail()),
  getState: vi.fn(() => h.fail()),
  duckPlayback: vi.fn(async () => h.fail()),
  restorePlayback: vi.fn(async () => h.fail()),
  seekPlayback: vi.fn(async () => h.fail()),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
}))
vi.mock('../../src/hostVolume.js', () => ({
  setHostVolume: vi.fn(async () => h.fail()),
  setHostVolumeAbsolute: vi.fn(async () => h.fail()),
}))
vi.mock('../../src/zone.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/zone.js')>()),
  setZone: vi.fn(async () => h.fail()),
  getEffectiveZone: vi.fn(() => 'kitchen'),
  prepareZoneForPlayback: vi.fn(async () => {}),
}))
vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-09-27T00:00:00Z' })),
}))
vi.mock('../../src/schedules.js', () => ({ fetchSchedule: vi.fn(async () => h.fail()) }))

import { scheduleBrowserRecoveryExit } from '../../src/browser.js'
import { ResolveNotFoundError } from '../../src/resolver/vpidExtraction.js'
import { registerBrowserRoutes } from '../../src/browserRoutes.js'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import type { Resolver } from '../../src/resolver/index.js'

const CHOSEN = { programme_id: 'b006qshd', title: 'In Our Time', href: '/sounds/brand/b006qshd' }

type Req = { method: 'GET' | 'POST'; url: string; body?: unknown }
const ROUTES: Record<string, Req> = {
  navigate: { method: 'POST', url: '/navigate', body: { url: 'https://example.test/' } },
  snapshot: { method: 'POST', url: '/snapshot', body: {} },
  action: { method: 'POST', url: '/action', body: { role: 'button', name: 'Play' } },
  search: { method: 'POST', url: '/search', body: { query: 'x' } },
  evaluate: { method: 'POST', url: '/evaluate', body: { script: '1' } },
  resolveOnDemand: { method: 'GET', url: '/resolve/on-demand?query=x' },
  resolveCandidates: { method: 'POST', url: '/resolve/candidates', body: { name: 'x' } },
  resolveChosen: { method: 'POST', url: '/resolve/chosen', body: CHOSEN },
  resolve: { method: 'POST', url: '/resolve', body: { kind: 'audio', name: 'x' } },
  play: { method: 'POST', url: '/play', body: { kind: 'audio', name: 'x' } },
  playChosen: { method: 'POST', url: '/play/chosen', body: CHOSEN },
  pause: { method: 'POST', url: '/pause' },
  unpause: { method: 'POST', url: '/unpause' },
  stop: { method: 'POST', url: '/stop' },
  state: { method: 'GET', url: '/state' },
  volumeDuck: { method: 'POST', url: '/volume/duck', body: {} },
  volumeRestore: { method: 'POST', url: '/volume/restore' },
  volumeHost: { method: 'POST', url: '/volume/host', body: { delta_percent: 5 } },
  outputZone: { method: 'POST', url: '/output/zone', body: { zone: 'kitchen' } },
  seek: { method: 'POST', url: '/seek', body: { position_s: 1 } },
  schedules: { method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-09-27' },
}

// Requests Fastify rejects before the handler runs: they must keep Fastify's
// own response on every route that gains a mapped error handler.
const INVALID: Record<string, Req & { raw?: string }> = {
  navigate: { method: 'POST', url: '/navigate', body: {} },
  resolveOnDemand: { method: 'GET', url: '/resolve/on-demand' },
  resolve: { method: 'POST', url: '/resolve', body: { kind: 'nope', name: 'x' } },
  resolveChosen: { method: 'POST', url: '/resolve/chosen', body: {} },
  play: { method: 'POST', url: '/play', body: { kind: 'audio' } },
  playChosen: { method: 'POST', url: '/play/chosen', body: {} },
  seek: { method: 'POST', url: '/seek', body: { position_s: -1 } },
  volumeHost: { method: 'POST', url: '/volume/host', body: { bogus: 1 } },
  resolveBadJson: { method: 'POST', url: '/resolve', raw: '{not json' },
  pauseBadJson: { method: 'POST', url: '/pause', raw: '{not json' },
}

const ERRORS: Record<string, () => unknown> = {
  plain: () => new Error('boom'),
  fatalBrowser: () => new Error('Target page, context or browser has been closed'),
  resolverUnknown: () => new ResolverError('unknown_entity', 404, 'no such thing'),
  resolverExhausted: () => new ResolverError('tier_exhausted', 502, 'all tiers failed', [{ tier: 'tier1', reason: 'no_match' }]),
  resolverNoTried: () => new ResolverError('tier_exhausted', 502, 'nothing tried'),
  resolveNotFound: () => new ResolveNotFoundError('not here'),
  nonError: () => 'raw-string',
}

const logs: Array<{ level: number; msg?: string; reqId?: string }> = []
let app: FastifyInstance
let server: TestServer

beforeAll(async () => {
  const sink = new Writable({
    write(chunk, _enc, cb) {
      for (const line of String(chunk).split('\n').filter(Boolean)) logs.push(JSON.parse(line))
      cb()
    },
  })
  app = Fastify({ logger: { level: 'info', stream: sink } })
  const resolver = {
    searchAudio: vi.fn(async () => h.fail()),
    resolveContent: vi.fn(async () => h.fail()),
  } as unknown as Resolver
  registerBrowserRoutes(app, { debugRoutes: true })
  registerResolveRoute(app, { resolver })
  registerPlayRoute(app, { resolver })
  server = await startTestServer(app)
})

afterAll(async () => { await server.close() })

beforeEach(() => {
  h.emptyCandidates = false
  h.pageOk = false
  vi.mocked(scheduleBrowserRecoveryExit).mockClear()
})

async function hit(req: Req & { raw?: string }) {
  const before = logs.length
  const hasBody = req.raw !== undefined || req.body !== undefined
  const res = await fetch(server.baseUrl + req.url, {
    method: req.method,
    headers: hasBody ? { 'content-type': 'application/json' } : {},
    body: req.raw ?? (req.body !== undefined ? JSON.stringify(req.body) : undefined),
  })
  const body = await res.text()
  await new Promise((r) => setTimeout(r, 20))
  const errorLogs = logs.slice(before)
    .filter((l) => l.level >= 40 || (l.msg !== 'incoming request' && l.msg !== 'request completed'))
    .map((l) => `${l.level}:${l.msg ?? ''}`)
  return {
    status: res.status,
    body,
    recoveryExit: vi.mocked(scheduleBrowserRecoveryExit).mock.calls.length,
    logs: errorLogs,
  }
}

describe('route error mapping (characterisation)', () => {
  for (const [route, req] of Object.entries(ROUTES)) {
    for (const [errName, make] of Object.entries(ERRORS)) {
      it(`${route} × ${errName}`, async () => {
        h.err = make()
        expect(await hit(req)).toMatchSnapshot()
      })
    }
  }

  it('resolveOnDemand × no candidates → 404 {error}', async () => {
    h.emptyCandidates = true
    h.pageOk = true
    const res = await hit(ROUTES.resolveOnDemand)
    expect(res.status).toBe(404)
    expect(JSON.parse(res.body)).toEqual({ error: 'No matching programme found for query: x' })
    expect(res).toMatchSnapshot()
  })

  // The page is up and the failure comes from the on-demand resolution step.
  for (const [errName, make] of Object.entries(ERRORS)) {
    it(`resolveOnDemand (resolution step) × ${errName}`, async () => {
      h.pageOk = true
      h.err = make()
      expect(await hit(ROUTES.resolveOnDemand)).toMatchSnapshot()
    })
  }

  for (const [route, req] of Object.entries(INVALID)) {
    it(`${route} × rejected before the handler`, async () => {
      h.err = new Error('handler must not run')
      expect(await hit(req)).toMatchSnapshot()
    })
  }
})
