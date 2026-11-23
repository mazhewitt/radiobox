/**
 * radiobox.span/v1 lines emitted by the resolver: turn_id inheritance through
 * the production onRequest hook on every turn-carrying route, and the
 * Prometheus-exporter fields (component, stage, ok, dur_ms) readable from the
 * line alone.
 */
import { randomUUID } from 'node:crypto'
import { Writable } from 'node:stream'
import Fastify from 'fastify'
import { describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../src/playRoute.js'
import { registerResolveRoute } from '../src/resolveRoute.js'
import { createResolver } from '../src/resolver/index.js'
import { registerTurnIdHook } from '../src/turnIdHook.js'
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
  // The real stopPlayback emits no span of its own, so /stop would otherwise
  // emit nothing to inspect. This probe emits a span from inside the /stop
  // handler so the turn_id scope the hook opened for that route is observable.
  stopPlayback: vi.fn(async () => {
    const { withSpan } = await import('../src/span.js')
    await withSpan('resolver.test.stop', {}, async () => {})
    return { state: 'idle' as const }
  }),
  pausePlayback: vi.fn(async () => ({ state: 'paused' as const })),
  unpausePlayback: vi.fn(async () => ({ state: 'playing' as const })),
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

const SCHEMA_MARKER = '"schema":"radiobox.span/v1"'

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

function spanLines(lines: string[]): string[] {
  return lines.filter(line => line.includes(SCHEMA_MARKER))
}

async function makeApp(stream: Writable): Promise<TestServer> {
  const app = Fastify({ logger: { stream, level: 'info' } })

  // The production hook index.ts registers, not a copy of it.
  registerTurnIdHook(app)

  const resolver = createResolver({
    getPage: async () => ({}) as any,
    getBrowserStatus: () => ({ state: 'ready' }),
    resolveStationId: (name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null,
    getVpnReadiness: async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }),
    getLiveFeedDecision: async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }),
    getCookieHeader: async () => '',
    log: { info: (obj, msg) => app.log.info(obj, msg), warn: (obj, msg) => app.log.warn(obj, msg) },
  })

  registerResolveRoute(app, { resolver })
  registerPlayRoute(app, { resolver })
  return startTestServer(app)
}

async function postAndCapture(
  path: string,
  body: unknown,
  turnId?: string,
): Promise<string[]> {
  const { lines, stream } = makeLogCapture()
  const server = await makeApp(stream)
  try {
    const headers: Record<string, string> = { 'content-type': 'application/json' }
    if (turnId) headers['x-radiobox-turn'] = turnId
    const resp = await fetch(`${server.baseUrl}${path}`, {
      method: 'POST',
      headers,
      body: JSON.stringify(body),
    })
    expect(resp.status).toBe(200)
  } finally {
    await server.close()
  }
  return spanLines(lines)
}

// ── tests ─────────────────────────────────────────────────────────────────────

describe('resolver turn_id inheritance on /play, /stop and /resolve', () => {
  const routes: Array<{ path: string; body: unknown }> = [
    { path: '/play', body: { kind: 'live_radio', name: 'radio4' } },
    { path: '/stop', body: {} },
    { path: '/resolve', body: { kind: 'live_radio', name: 'radio4' } },
  ]
  for (const route of routes) {
    // spec: latency-observability/resolver-inherits-turn-id-from-orchestrator
    it(`every span emitted while handling ${route.path} carries the inbound X-Radiobox-Turn`, async () => {
      const turnId = randomUUID()
      const lines = await postAndCapture(route.path, route.body, turnId)

      expect(lines.length).toBeGreaterThan(0)
      for (const line of lines) {
        const span = JSON.parse(line)
        expect(span.turn_id).toBe(turnId)
        expect(span.attrs.turn_id_origin).toBeUndefined()
      }
    })
  }
})

describe('resolver span lines feed a Prometheus exporter', () => {
  // spec: latency-observability/schema-fields-cover-prometheus-exporter-needs
  it('a span line alone yields a radiobox_stage_duration_ms_bucket{component, stage, ok} observation', async () => {
    const lines = await postAndCapture('/play', { kind: 'live_radio', name: 'radio4' }, randomUUID())

    expect(lines.length).toBeGreaterThan(0)
    // A Tier 2 exporter reads nothing but the line: labels and the observed
    // value must all be present on it, with no other component-side input.
    const observations = lines.map(line => {
      const span = JSON.parse(line)
      return {
        labels: { component: span.component, stage: span.stage, ok: span.ok },
        value: span.dur_ms,
      }
    })
    for (const obs of observations) {
      expect(typeof obs.labels.component).toBe('string')
      expect(obs.labels.component.length).toBeGreaterThan(0)
      expect(typeof obs.labels.stage).toBe('string')
      expect(obs.labels.stage.length).toBeGreaterThan(0)
      expect(typeof obs.labels.ok).toBe('boolean')
      expect(typeof obs.value).toBe('number')
      expect(Number.isFinite(obs.value)).toBe(true)
    }
    const stages = observations.map(o => o.labels.stage)
    expect(stages).toContain('resolver.tier2')
    expect(stages).toContain('resolver.mpv.first_playing')
  })
})
