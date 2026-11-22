/**
 * Tests for turn_id propagation and span emission in the resolver (tasks 4.6–4.7).
 *
 * Uses a Fastify test instance with a captured Pino stream so span JSON lines
 * can be asserted without a real BBC network or mpv process.
 */
import { randomUUID } from 'node:crypto'
import { Writable } from 'node:stream'
import Fastify from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../src/playRoute.js'
import { createResolver } from '../src/resolver/index.js'
import { runWithTurnId, withSpan } from '../src/span.js'
import type { TestServer } from './helpers/server.js'
import { startTestServer } from './helpers/server.js'

// ── module mocks ──────────────────────────────────────────────────────────────

vi.mock('../src/browser.js', () => ({
  getPage: vi.fn(async () => ({})),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(),
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
}))

vi.mock('../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({
    connected: true,
    detected_country: 'GB',
    last_check: '2026-05-06T00:00:00Z',
  })),
}))

vi.mock('../src/cookieJar.js', () => ({
  getCookieHeader: vi.fn(async () => ''),
}))

vi.mock('../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null),
  resolvePodcastId: vi.fn(() => null),
  getBrandLabel: vi.fn(() => null),
}))

vi.mock('../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(async () => ({
    tier: 'tier2',
    title: 'Radio 4',
    stream_url: 'https://example.invalid/r4.m3u8',
    programme_id: null,
    vpid: null,
    expires_at: null,
  })),
  resolveOnDemand: vi.fn(async () => ({
    tier: 'tier2',
    title: 'Test Programme',
    stream_url: 'https://example.invalid/prog.m3u8',
    programme_id: null,
    vpid: null,
    expires_at: null,
  })),
}))

vi.mock('../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(async () => ({
    tier: 'tier1',
    title: 'Test Episode',
    stream_url: 'https://podcasts.files.bbci.co.uk/test.mp3',
    programme_id: 'b006qykl',
    vpid: null,
    expires_at: null,
  })),
}))

vi.mock('../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(async () => ({
    candidates: [{ programme_id: 'b006qykl', title: 'Test Episode', href: '/sounds/play/b006qykl', source: 'tier1' }],
    rankPathPre: 'catalog_short_circuit',
    tier1Count: 1,
    tier3Count: 0,
    tier3BrandsProbed: 0,
    tier3BrandsPromoted: 0,
    shortCircuitedTier3: true,
    chosenProgrammeId: 'b006qykl',
  })),
  setCatalogCache: vi.fn(),
}))

vi.mock('../src/resolver/vpidExtraction.js', () => ({
  resolveOnDemand: vi.fn(async () => ({ title: 'Test Episode', id: 'b006qykl', vpid: 'b006qykl' })),
}))

let mockMediaTime = 0
vi.mock('../src/playback.js', () => ({
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  startPlayback: vi.fn(async () => {}),
  stopPlayback: vi.fn(async () => ({ state: 'idle' as const })),
  pausePlayback: vi.fn(async () => ({ state: 'paused' as const })),
  unpausePlayback: vi.fn(async () => ({ state: 'playing' as const })),
  // The first-playing gate now requires advancing playback-time. Each call
  // bumps mediaTime past the 0.5s delta so the gate is satisfied on tick 2.
  getState: vi.fn(() => ({
    state: 'playing' as const,
    title: 'Radio 4',
    mediaTime: mockMediaTime += 1,
    startedAt: new Date().toISOString(),
  })),
}))

vi.mock('../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => {}),
  initAuthState: vi.fn(),
}))

// ── helpers ───────────────────────────────────────────────────────────────────

function makeLogCapture() {
  const lines: string[] = []
  const stream = new Writable({
    write(chunk: Buffer, _enc: BufferEncoding, cb: () => void) {
      lines.push(chunk.toString())
      cb()
    },
  })
  return { lines, stream }
}

function spansFrom(lines: string[]): Array<Record<string, unknown>> {
  const result: Array<Record<string, unknown>> = []
  for (const line of lines) {
    if (line.includes('"schema":"radiobox.span/v1"') || line.includes('"schema": "radiobox.span/v1"')) {
      try {
        result.push(JSON.parse(line.trim()))
      } catch {
        // ignore malformed lines
      }
    }
  }
  return result
}

async function makeApp(_logLines: string[], stream: Writable): Promise<TestServer> {
  const app = Fastify({ logger: { stream, level: 'info' } })

  // same hook as index.ts
  app.addHook('onRequest', (req, _reply, done) => {
    const headerTurnId = req.headers['x-radiobox-turn'] as string | undefined
    const turnId = headerTurnId ?? randomUUID()
    const origin: 'inherited' | 'self' = headerTurnId ? 'inherited' : 'self'
    runWithTurnId(turnId, origin, req.log, done)
  })

  const resolver = createResolver({
    getPage: async () => ({}) as any,
    getBrowserStatus: () => ({ state: 'ready' }),
    resolveStationId: (name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null,
    getVpnReadiness: async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }),
    getLiveFeedDecision: async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }),
    getCookieHeader: async () => '',
    log: { info: (obj, msg) => app.log.info(obj, msg), warn: (obj, msg) => app.log.warn(obj, msg) },
  })

  registerPlayRoute(app, { resolver })
  return startTestServer(app)
}

// ── tests ─────────────────────────────────────────────────────────────────────

describe('span propagation — /play with X-Radiobox-Turn header (task 4.6)', () => {
  // spec: latency-observability/tier-spans-emitted-with-outcome
  // spec: latency-observability/resolver-test-asserts-inbound-header-is-honoured
  it('emits tier1/tier2/tier3/mpv spans and propagates turn_id for audio kind', async () => {
    const { lines, stream } = makeLogCapture()
    const server = await makeApp(lines, stream)
    const turnId = randomUUID()

    try {
      const resp = await fetch(`${server.baseUrl}/play`, {
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          'x-radiobox-turn': turnId,
        },
        body: JSON.stringify({ kind: 'audio', name: 'Test Episode' }),
      })
      expect(resp.status).toBe(200)
    } finally {
      await server.close()
    }

    const spans = spansFrom(lines)
    const stages = spans.map(s => s.stage as string)

    expect(stages).toContain('resolver.tier1')
    expect(stages).toContain('resolver.tier2')
    expect(stages).toContain('resolver.tier3')
    expect(stages).toContain('resolver.mpv.first_playing')

    for (const span of spans) {
      expect(span.turn_id).toBe(turnId)
    }

    // exactly one tier span has outcome 'win'
    const tierSpans = spans.filter(s => ['resolver.tier1', 'resolver.tier2', 'resolver.tier3'].includes(s.stage as string))
    const winners = tierSpans.filter(s => (s.attrs as Record<string, unknown>)?.outcome === 'win')
    expect(winners.length).toBe(1)
  })

  it('emits tier1/tier2/tier3/mpv spans and propagates turn_id for live_radio kind', async () => {
    const { lines, stream } = makeLogCapture()
    const server = await makeApp(lines, stream)
    const turnId = randomUUID()

    try {
      const resp = await fetch(`${server.baseUrl}/play`, {
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          'x-radiobox-turn': turnId,
        },
        body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
      })
      expect(resp.status).toBe(200)
    } finally {
      await server.close()
    }

    const spans = spansFrom(lines)
    const stages = spans.map(s => s.stage as string)

    expect(stages).toContain('resolver.tier1')
    expect(stages).toContain('resolver.tier2')
    expect(stages).toContain('resolver.tier3')
    expect(stages).toContain('resolver.mpv.first_playing')

    for (const span of spans) {
      expect(span.turn_id).toBe(turnId)
      expect((span.attrs as Record<string, unknown>)?.turn_id_origin).toBeUndefined()
    }
  })
})

describe('span propagation — missing X-Radiobox-Turn header (task 4.7)', () => {
  // spec: latency-observability/missing-header-is-tolerated-not-rejected
  it('generates a self turn_id and still emits spans when header is absent', async () => {
    const { lines, stream } = makeLogCapture()
    const server = await makeApp(lines, stream)

    try {
      const resp = await fetch(`${server.baseUrl}/play`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
      })
      expect(resp.status).toBe(200)
    } finally {
      await server.close()
    }

    const spans = spansFrom(lines)
    expect(spans.length).toBeGreaterThan(0)

    // All spans share a consistent (self-generated) turn_id
    const turnIds = new Set(spans.map(s => s.turn_id as string))
    expect(turnIds.size).toBe(1)
    const [selfTurnId] = turnIds
    expect(selfTurnId).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i)

    // Every span for a self-minted turn is tagged so the missing header is observable
    for (const span of spans) {
      expect((span.attrs as Record<string, unknown>)?.turn_id_origin).toBe('self')
    }
  })
})

describe('span timestamps — ts field (archive time filters)', () => {
  function assertTs(span: Record<string, unknown>) {
    const ts = span.ts
    expect(typeof ts).toBe('string')
    expect(new Date(ts as string).toISOString()).toBe(ts)
    expect(ts).toBe(new Date((span.t_start_unix_ns as number) / 1e6).toISOString())
  }

  it('pino-path spans carry an ISO-8601 ts matching t_start_unix_ns', async () => {
    const { lines, stream } = makeLogCapture()
    const server = await makeApp(lines, stream)

    try {
      const resp = await fetch(`${server.baseUrl}/play`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
      })
      expect(resp.status).toBe(200)
    } finally {
      await server.close()
    }

    const spans = spansFrom(lines)
    expect(spans.length).toBeGreaterThan(0)
    for (const span of spans) assertTs(span)
  })

  it('bare stderr-fallback spans carry the same ts shape', async () => {
    const written: string[] = []
    const spy = vi.spyOn(process.stderr, 'write').mockImplementation(((chunk: any) => {
      written.push(String(chunk))
      return true
    }) as any)
    try {
      await withSpan('resolver.test.bare', { k: 'v' }, async () => 'ok')
    } finally {
      spy.mockRestore()
    }

    const spans = spansFrom(written)
    expect(spans.length).toBe(1)
    expect(spans[0].stage).toBe('resolver.test.bare')
    assertTs(spans[0])
  })
})
