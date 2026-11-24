/**
 * latency-observability: a VPN-required tier is skipped without the VPN.
 *
 * With the VPN not connected to a UK exit, an on-demand search
 * (`audio_search`) emits all three tier spans as skips with
 * `skip_reason = "vpn_unavailable"` and fails with that same 503, while a
 * tier1 (RSS) candidate does not need the VPN: tier1 is attempted and
 * tier2/tier3 skip with `tier1_path`.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { ResolverError } from '../../src/types.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn() }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { createResolver } from '../../src/resolver/index.js'

type Span = { stage: string; attrs: Record<string, unknown> }

let spans: Span[] = []
let getPageCalls = 0

function vpnDownDeps() {
  return {
    getPage: vi.fn(async () => { getPageCalls += 1; return {} as any }),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({
      connected: false, detected_country: 'CH', last_check: '2026-05-20T00:00:00Z',
    })),
    getCookieHeader: vi.fn(async () => undefined),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

async function run(call: (r: ReturnType<typeof createResolver>) => Promise<unknown>) {
  const resolver = createResolver(vpnDownDeps())
  const log = {
    info: (obj: Record<string, unknown>) => {
      if (obj.schema !== 'radiobox.span/v1') return
      const { stage, attrs } = JSON.parse(JSON.stringify(obj))
      spans.push({ stage, attrs })
    },
  }
  return await new Promise<{ result?: unknown; error?: unknown }>((resolve) => {
    runWithTurnId('t', 'inherited', log, () => {
      call(resolver).then(result => resolve({ result }), error => resolve({ error }))
    })
  })
}

const tierSpans = () => spans.filter(s => s.stage.startsWith('resolver.tier'))

const rssCandidate: Candidate = {
  programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1',
}

beforeEach(() => {
  vi.resetAllMocks()
  spans = []
  getPageCalls = 0
})

describe('latency-observability — VPN-required tier skip', () => {
  // spec: latency-observability/vpn-required-tier-is-skipped-without-vpn
  it('without the VPN, audio_search skips every tier with vpn_unavailable and fails 503 while a tier1 candidate still resolves', async () => {
    const { error } = await run(r => r.resolveContent({ kind: 'audio_search', name: 'In Our Time' }))
    expect(error).toBeInstanceOf(ResolverError)
    expect((error as ResolverError).kind).toBe('vpn_unavailable')
    expect((error as ResolverError).status).toBe(503)
    expect(tierSpans()).toEqual([
      { stage: 'resolver.tier1', attrs: { outcome: 'skip', skip_reason: 'vpn_unavailable' } },
      { stage: 'resolver.tier2', attrs: { outcome: 'skip', skip_reason: 'vpn_unavailable' } },
      { stage: 'resolver.tier3', attrs: { outcome: 'skip', skip_reason: 'vpn_unavailable' } },
    ])
    expect(getPageCalls).toBe(0)

    spans = []
    vi.mocked(resolvePodcast).mockResolvedValue({
      tier: 'tier1', title: 'Ep', stream_url: 'https://rss/ep.mp3', programme_id: 'b006qykl', vpid: null, expires_at: null,
    } as any)
    const { result, error: rssError } = await run(r => r.resolveContent({ kind: 'audio_candidate', candidate: rssCandidate }))
    expect(rssError).toBeUndefined()
    expect((result as any).stream_url).toBe('https://rss/ep.mp3')
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledTimes(1)
    expect(tierSpans()).toEqual([
      { stage: 'resolver.tier1', attrs: { outcome: 'win' } },
      { stage: 'resolver.tier2', attrs: { outcome: 'skip', skip_reason: 'tier1_path' } },
      { stage: 'resolver.tier3', attrs: { outcome: 'skip', skip_reason: 'tier1_path' } },
    ])
  })
})
