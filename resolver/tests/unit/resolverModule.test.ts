/**
 * Unit tests for the deepened resolver cascade module
 * (`resolver/src/resolver/`). The Resolver is constructed with fully-stubbed
 * deps — no real Playwright, no real network, no real VPN check. Spans are
 * captured via runWithTurnId + a custom log sink so we can assert the exact
 * `(stage, attrs)` sequence each cascade entry emits.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

// ── module mocks ──────────────────────────────────────────────────────────────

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

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(),
}))

// ── span capture helper (task 4.2) ────────────────────────────────────────────

interface CapturedSpan {
  stage: string
  attrs: Record<string, unknown>
  ok: boolean
}

function captureSpans<T>(fn: () => Promise<T>): Promise<{ result: T; spans: CapturedSpan[] }> {
  return new Promise((resolve, reject) => {
    const spans: CapturedSpan[] = []
    const log = {
      info: (obj: Record<string, unknown>) => {
        if (obj.schema === 'radiobox.span/v1') {
          spans.push({
            stage: obj.stage as string,
            attrs: (obj.attrs as Record<string, unknown>) ?? {},
            ok: obj.ok as boolean,
          })
        }
      },
    }
    runWithTurnId('test-turn', 'self', log, () => {
      fn().then(result => resolve({ result, spans })).catch(reject)
    })
  })
}

function captureSpansAndError<T>(fn: () => Promise<T>): Promise<{ error: unknown; spans: CapturedSpan[] }> {
  return new Promise((resolve) => {
    const spans: CapturedSpan[] = []
    const log = {
      info: (obj: Record<string, unknown>) => {
        if (obj.schema === 'radiobox.span/v1') {
          spans.push({
            stage: obj.stage as string,
            attrs: (obj.attrs as Record<string, unknown>) ?? {},
            ok: obj.ok as boolean,
          })
        }
      },
    }
    runWithTurnId('test-turn', 'self', log, () => {
      fn()
        .then(() => resolve({ error: null, spans }))
        .catch(error => resolve({ error, spans }))
    })
  })
}

// ── deps stub builder ─────────────────────────────────────────────────────────

interface StubOverrides {
  resolveStationId?: (name: string) => string | null
  vpnConnected?: boolean
  vpnCountry?: string | null
  browserState?: string
}

async function buildResolver(overrides: StubOverrides = {}) {
  const { createResolver } = await import('../../src/resolver/index.js')

  const deps = {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: overrides.browserState ?? 'ready' })),
    resolveStationId: vi.fn(overrides.resolveStationId ?? ((name: string) =>
      name === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => ({
      connected: overrides.vpnConnected ?? true,
      detected_country: overrides.vpnCountry ?? 'GB',
      last_check: '2026-05-20T00:00:00Z',
    })),
    getCookieHeader: vi.fn(async (_url?: string) => 'session=stub'),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }

  return { resolver: createResolver(deps), deps }
}

beforeEach(() => {
  vi.clearAllMocks()
})

// ── tests ─────────────────────────────────────────────────────────────────────

describe('Resolver.resolveContent — live_radio', () => {
  it('emits tier1(skip:live_radio), tier2(win), tier3(skip:live_radio_no_tier3) when T2 wins', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockResolvedValueOnce({
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: 'https://example.invalid/r4.m3u8',
      programme_id: null,
      vpid: null,
      expires_at: null,
    })

    const { resolver, deps } = await buildResolver()

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    expect(result.tier).toBe('tier2')
    expect(result.title).toBe('Radio 4')
    expect(result.stream_url).toBe('https://example.invalid/r4.m3u8')

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'live_radio' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'live_radio_no_tier3' })

    expect(deps.getCookieHeader).toHaveBeenCalledWith('https://www.bbc.co.uk')
  })

  it('throws tier_exhausted with tried=[tier2] when T2 fails (no T3 live fallback)', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockRejectedValueOnce(new Error('MediaSelector down'))

    const { resolver } = await buildResolver()

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    expect(error).toBeInstanceOf(Error)
    const err = error as { kind?: string; status?: number; tried?: Array<{ tier: string; reason: string }> }
    expect(err.kind).toBe('tier_exhausted')
    expect(err.status).toBe(422)
    expect(err.tried).toEqual([{ tier: 'tier2', reason: 'MediaSelector down' }])

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[1].attrs).toMatchObject({ outcome: 'miss' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'live_radio_no_tier3' })
  })

  it('emits tier2 skip with vpn_unavailable when VPN is not GB', async () => {
    const { resolver } = await buildResolver({ vpnCountry: 'US' })

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    expect((error as { kind?: string }).kind).toBe('tier_exhausted')
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'vpn_unavailable' })
  })

  it('throws unknown_entity (404) when the station name is not in the catalog', async () => {
    const { resolver } = await buildResolver()

    const { error } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Bogus Station' }))

    expect((error as { kind?: string; status?: number }).kind).toBe('unknown_entity')
    expect((error as { status?: number }).status).toBe(404)
  })
})

describe('Resolver.resolveContent — audio_candidate (tier1 RSS)', () => {
  it('emits tier1(win) + tier2(skip:tier1_path) + tier3(skip:tier1_path) and returns the RSS resolved object', async () => {
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1',
      title: 'Test Episode',
      stream_url: 'https://podcasts.files.bbci.co.uk/x.mp3',
      programme_id: 'b006qykl',
      vpid: null,
      expires_at: null,
    })

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qykl',
      title: 'Test Episode',
      href: '/sounds/play/b006qykl',
      source: 'tier1',
    }

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(result.tier).toBe('tier1')
    expect(result.stream_url).toBe('https://podcasts.files.bbci.co.uk/x.mp3')
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
  })

  it('throws tier_exhausted with tried=[tier1] when RSS fails', async () => {
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockRejectedValueOnce(new Error('feed 404'))

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qykl',
      title: 'Test Episode',
      href: '/sounds/play/b006qykl',
      source: 'tier1',
    }

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const err = error as { kind?: string; tried?: Array<{ tier: string }> }
    expect(err.kind).toBe('tier_exhausted')
    expect(err.tried).toEqual([{ tier: 'tier1', reason: 'feed 404' }])

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
  })
})

describe('Resolver.resolveContent — audio_candidate (tier3 → tier2)', () => {
  it('emits tier1(skip:tier3_candidate), tier3(win), tier2(win) for a tier3 candidate that resolves via VPID + MediaSelector', async () => {
    const { resolveOnDemand: vpidExtract } = await import('../../src/resolver/vpidExtraction.js')
    vi.mocked(vpidExtract).mockResolvedValueOnce({
      title: 'Desert Island Discs',
      id: 'm0028y0m',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    })

    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockResolvedValueOnce({
      tier: 'tier3',
      title: 'Desert Island Discs',
      stream_url: 'https://example.invalid/did.m3u8',
      programme_id: null,
      vpid: 'b01b8xkp',
      expires_at: '2026-05-30T00:00:00Z',
    })

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
      source: 'tier3',
    }

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(result.tier).toBe('tier3')
    expect(result.programme_id).toBe('m0028y0m')
    expect(result.vpid).toBe('b01b8xkp')

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier3_candidate' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'win' })
  })

  it('throws tier_exhausted with tried=[tier3] and emits tier2 skip(tier3_browser_failed) when VPID extraction fails', async () => {
    const { resolveOnDemand: vpidExtract } = await import('../../src/resolver/vpidExtraction.js')
    vi.mocked(vpidExtract).mockRejectedValueOnce(new Error('VPID not found'))

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
      source: 'tier3',
    }

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const err = error as { kind?: string; tried?: Array<{ tier: string }> }
    expect(err.kind).toBe('tier_exhausted')
    expect(err.tried).toEqual([{ tier: 'tier3', reason: 'VPID not found' }])
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier3_browser_failed' })
  })

  it('throws tier_exhausted with tried=[tier2] when T3 succeeds but T2 fails (label fixed: was tier3 in pre-refactor copy)', async () => {
    const { resolveOnDemand: vpidExtract } = await import('../../src/resolver/vpidExtraction.js')
    vi.mocked(vpidExtract).mockResolvedValueOnce({
      title: 'Desert Island Discs',
      id: 'm0028y0m',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    })
    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockRejectedValueOnce(new Error('selectionunavailable'))

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
      source: 'tier3',
    }

    const { error } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect((error as { tried?: Array<{ tier: string }> }).tried)
      .toEqual([{ tier: 'tier2', reason: 'selectionunavailable' }])
  })

  it('returns browser_unavailable when getBrowserStatus is not ready', async () => {
    const { resolver } = await buildResolver({ browserState: 'recovering' })

    const candidate: Candidate = {
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
      source: 'tier3',
    }

    const { error } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const err = error as { kind?: string; status?: number }
    expect(err.kind).toBe('browser_unavailable')
    expect(err.status).toBe(503)
  })
})

// Don't add a "not-in-catalog PID must not hit tier1 RSS" test here: this
// file mocks `mergedSearch.js` at module scope, so a test can only
// hand-construct a Candidate and drive the `candidate.source` branch, which
// was already correct before that fix. One was tried and removed — reverting
// the fix left it green while three tests in `mergedSearch.test.ts` failed.
// That file is where the coverage belongs.

describe('Resolver.resolveContent — audio_search', () => {
  it('picks the best candidate and resolves via tier1 RSS', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [
        { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1' },
      ],
      rankPathPre: 'catalog_short_circuit',
      tier1Count: 1,
      tier3Count: 0,
      tier3BrandsProbed: 0,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: true,
      chosenProgrammeId: 'b006qykl',
    })

    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1',
      title: 'Desert Island Discs — Latest',
      stream_url: 'https://podcasts.files.bbci.co.uk/did.mp3',
      programme_id: 'b006qykl',
      vpid: null,
      expires_at: null,
    })

    const { resolver } = await buildResolver()

    const { result } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'Desert Island Discs' }))

    expect(result.tier).toBe('tier1')
    expect(result.stream_url).toBe('https://podcasts.files.bbci.co.uk/did.mp3')
  })

  it('throws unknown_entity (404) when the merged search returns no candidates', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [],
      rankPathPre: 'merged',
      tier1Count: 0,
      tier3Count: 0,
      tier3BrandsProbed: 0,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: false,
      chosenProgrammeId: null,
    })

    const { resolver } = await buildResolver()

    const { error } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'unknown programme' }))

    const err = error as { kind?: string; status?: number }
    expect(err.kind).toBe('unknown_entity')
    expect(err.status).toBe(404)
  })
})

describe('Resolver.searchAudio — candidate-list path', () => {
  it('emits tier1(win), tier2(skip:search_only), tier3(skip:catalog_short_circuit) when the merged result short-circuits T3', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [
        { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1' },
      ],
      rankPathPre: 'catalog_short_circuit',
      tier1Count: 1,
      tier3Count: 0,
      tier3BrandsProbed: 0,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: true,
      chosenProgrammeId: 'b006qykl',
    })

    const { resolver } = await buildResolver()

    const { result, spans } = await captureSpans(() =>
      resolver.searchAudio('Desert Island Discs'))

    expect(result.candidates.length).toBe(1)
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'search_only' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'catalog_short_circuit' })
  })

  it('emits tier1(win), tier2(skip:search_only), tier3(win) when T1 + T3 merge produces both', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [
        { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1' },
        { programme_id: 'p0g0t1l9', title: 'Desert Island Discs Archive', href: '/sounds/series/p0g0t1l9', source: 'tier3' },
      ],
      rankPathPre: 'merged',
      tier1Count: 1,
      tier3Count: 1,
      tier3BrandsProbed: 1,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: false,
      chosenProgrammeId: 'b006qykl',
    })

    const { resolver } = await buildResolver()

    const { spans } = await captureSpans(() => resolver.searchAudio('Desert Island Discs'))

    expect(spans[0].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[2].attrs).not.toHaveProperty('skip_reason')
  })

  it('emits tier1(miss), tier3(miss) when neither tier produced candidates', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [],
      rankPathPre: 'merged',
      tier1Count: 0,
      tier3Count: 0,
      tier3BrandsProbed: 0,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: false,
      chosenProgrammeId: null,
    })

    const { resolver } = await buildResolver()

    const { spans } = await captureSpans(() => resolver.searchAudio('nothing'))

    expect(spans[0].attrs).toMatchObject({ outcome: 'miss' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'miss' })
  })
})
