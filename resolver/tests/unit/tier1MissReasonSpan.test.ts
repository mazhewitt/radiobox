// spec: latency-observability/tier-1-miss-names-its-cause
/**
 * latency-observability: the `resolver.tier1` span names the cause of a miss,
 * and a transient failure that the bounded retry absorbs is a win with no
 * `miss_reason`. Unlike cascadeSpanCharacterisation.test.ts this runs the
 * REAL tier1 RSS fetch (retry included) behind a stubbed global fetch, so the
 * span reflects what the retry actually did.
 */
import { describe, it, expect, vi, afterEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'
import { createResolver } from '../../src/resolver/index.js'

const RSS = `<?xml version="1.0"?><rss version="2.0"><channel><title>Show</title>
<item><title>Ep One</title><enclosure url="https://rss.example/ep1.mp3" type="audio/mpeg"/></item>
</channel></rss>`

function deps() {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

// Each case uses its own programme id so the feed cache never carries over.
const candidate = (pid: string): Candidate => ({ programme_id: pid, title: 'Show', href: `/sounds/brand/${pid}`, source: 'tier1' })

async function resolveWithSpans(pid: string) {
  const spans: { stage: string; attrs: Record<string, unknown>; ok: boolean }[] = []
  const log = {
    info: (obj: Record<string, unknown>) => {
      if (obj.schema !== 'radiobox.span/v1') return
      const { stage, attrs, ok } = JSON.parse(JSON.stringify(obj))
      spans.push({ stage, attrs, ok })
    },
  }
  const resolver = createResolver(deps())
  const outcome = await new Promise<{ result?: any; error?: any }>((resolve) => {
    runWithTurnId('t', 'inherited', log, () => {
      resolver.resolveContent({ kind: 'audio_candidate', candidate: candidate(pid) })
        .then(result => resolve({ result }), error => resolve({ error }))
    })
  })
  return { ...outcome, tier1: spans.filter(s => s.stage === 'resolver.tier1') }
}

const ok = () => new Response(RSS, { status: 200 })

afterEach(() => { vi.unstubAllGlobals() })

describe('tier1 span names its miss cause; a retried blip is a win', () => {
  it.each([
    ['network throw', () => { throw new TypeError('fetch failed') }],
    ['HTTP 503', () => new Response('busy', { status: 503 })],
  ])('transient %s then success on the bounded retry → outcome win, no miss_reason', async (_label, first) => {
    const fetchMock = vi.fn().mockImplementationOnce(async () => first()).mockImplementation(async () => ok())
    vi.stubGlobal('fetch', fetchMock)
    const pid = `b0retry${_label.length}`
    const { result, error, tier1 } = await resolveWithSpans(pid)
    expect(error).toBeUndefined()
    expect(result).toMatchObject({ tier: 'tier1', stream_url: 'https://rss.example/ep1.mp3' })
    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(tier1).toHaveLength(1)
    expect(tier1[0].attrs).toEqual({ outcome: 'win' })
    expect('miss_reason' in tier1[0].attrs).toBe(false)
  })

  it.each([
    ['fetch_failed', () => { throw new TypeError('fetch failed') }],
    ['http_error', () => new Response('busy', { status: 503 })],
  ])('both attempts fail → outcome miss, miss_reason %s', async (reason, failure) => {
    const fetchMock = vi.fn(async () => failure())
    vi.stubGlobal('fetch', fetchMock)
    const { error, tier1 } = await resolveWithSpans(`b0miss${reason}`)
    expect(error).toBeDefined()
    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(tier1).toHaveLength(1)
    expect(tier1[0].attrs).toEqual({ outcome: 'miss', miss_reason: reason })
    expect(tier1[0].ok).toBe(false)
  })
})
