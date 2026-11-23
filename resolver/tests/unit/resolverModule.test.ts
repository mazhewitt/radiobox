/**
 * Unit tests for the deepened resolver cascade module
 * (`resolver/src/resolver/`). The Resolver is constructed with fully-stubbed
 * deps — no real Playwright, no real network, no real VPN check. Spans are
 * captured via runWithTurnId + a custom log sink so we can assert the exact
 * `(stage, attrs)` sequence each cascade entry emits.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { ResolverError } from '../../src/types.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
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

vi.mock('../../src/resolver/brandEpisode.js', () => ({
  resolveBrandEpisodeVpid: vi.fn(),
}))

// ── span capture helper (task 4.2) ────────────────────────────────────────────

interface CapturedSpan {
  stage: string
  attrs: Record<string, unknown>
  ok: boolean
  /** The span's measured duration. Captured so a test can assert that a span
   *  actually WRAPS the work it claims to time — a span opened around an empty
   *  callback still has the right stage, outcome and count, and reports ~0 ms. */
  durMs: number
}

/**
 * Snapshot `attrs` AT EMIT TIME, the way a real logger transport does.
 *
 * `withSpan` passes `attrs` by reference and emits from a `finally`, so a sink
 * that merely stored the object would also show mutations made *after* the
 * span was logged — and a test asserting such an attribute would pass while
 * production logs never carried it. Deep-copying here makes these assertions
 * mean what they claim.
 */
function snapshotAttrs(attrs: unknown): Record<string, unknown> {
  return JSON.parse(JSON.stringify(attrs ?? {}))
}

function captureSpans<T>(fn: () => Promise<T>): Promise<{ result: T; spans: CapturedSpan[] }> {
  return new Promise((resolve, reject) => {
    const spans: CapturedSpan[] = []
    const log = {
      info: (obj: Record<string, unknown>) => {
        if (obj.schema === 'radiobox.span/v1') {
          spans.push({
            stage: obj.stage as string,
            attrs: snapshotAttrs(obj.attrs),
            ok: obj.ok as boolean,
            durMs: (obj.dur_ms as number) ?? 0,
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
            attrs: snapshotAttrs(obj.attrs),
            ok: obj.ok as boolean,
            durMs: (obj.dur_ms as number) ?? 0,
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
  liveFeedDecision?: { feed: 'uk' | 'ww'; degraded: boolean; basis: string }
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
    // Production wires vpn.ts's timeout-aware decision; by default the stub
    // applies the real rule to the stubbed readiness with no probe history.
    getLiveFeedDecision: vi.fn(async () => overrides.liveFeedDecision as any ?? decideLiveFeed({
      connected: overrides.vpnConnected ?? true,
      detected_country: overrides.vpnCountry ?? 'GB',
      last_check: '2026-05-20T00:00:00Z',
    }, null, 0, Date.now())),
  }

  return { resolver: createResolver(deps), deps }
}

beforeEach(() => {
  vi.clearAllMocks()
})

// ── tests ─────────────────────────────────────────────────────────────────────

describe('Resolver.resolveContent — live_radio', () => {
  // spec: content-resolution/live-radio-resolve-emits-all-three-tier-spans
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

  // Replaces the former 'emits tier2 skip with vpn_unavailable when VPN is not
  // GB'. That test encoded the behaviour this change deliberately reverses: a
  // non-UK exit used to fail the whole turn (skip -> tier_exhausted -> 422).
  // Per .scratch/bbc-vpn-uk-exit-blocked/03 it now degrades to BBC's WW feed.
  // spec: content-resolution-service/gluetun-is-not-connected-but-live-radio-still-plays
  // spec: content-resolution/vpn-is-not-available-live-radio-degrades-to-the-international-feed
  // spec: live-radio/uk-rights-regression-is-detected-and-degrades-rather-than-failing
  it('degrades live radio to the WW feed when VPN is not GB, instead of failing', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockResolvedValueOnce({
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: 'https://example.invalid/ww/bbc_radio_fourfm.m3u8',
      programme_id: null,
      vpid: null,
      expires_at: null,
    })

    const { resolver } = await buildResolver({ vpnCountry: 'US' })

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    expect(result.stream_url).toBe('https://example.invalid/ww/bbc_radio_fourfm.m3u8')
    expect(t2LiveRadio).toHaveBeenCalledWith('bbc_radio_fourfm', 'Radio 4', undefined, 'ww')
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', feed: 'ww', degraded: true })
  })

  // The single highest-value test in this file. Decision 2 of issue 03 makes the
  // box deliberately silent about degraded mode on a successful turn, so a leak
  // of the WW feed into the healthy path would be inaudible until someone
  // noticed the wrong programme playing during a rights-restricted slot.
  it('uses the UK feed and does not mark degraded when VPN is GB', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockResolvedValueOnce({
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: 'https://example.invalid/uk/bbc_radio_fourfm.m3u8',
      programme_id: null,
      vpid: null,
      expires_at: null,
    })

    const { resolver } = await buildResolver()

    const { spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    expect(t2LiveRadio).toHaveBeenCalledWith('bbc_radio_fourfm', 'Radio 4', 'session=stub', 'uk')
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', feed: 'uk', degraded: false })
  })

  // .scratch/bbc-live-stall-recovery/03: a transient readiness timeout with a
  // recent good GB answer is not a geo-block. The raw readiness stays
  // connected:false (that is vpn.ts's job, pinned in liveFeedDecision.test.ts);
  // live radio follows the separate feed decision and stays on UK.
  // spec: content-resolution-service/a-readiness-timeout-shortly-after-a-good-uk-answer-does-not-degrade-live-radio
  // spec: content-resolution/a-transient-probe-timeout-after-a-recent-good-uk-answer-keeps-live-radio-on-the-uk-feed
  // spec: live-radio/a-transient-readiness-timeout-after-a-recent-good-uk-answer-stays-on-the-uk-feed
  it('resolves the UK feed, not degraded, with a feed_basis attr when the decision is the timeout override', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockResolvedValueOnce({
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: 'https://example.invalid/uk/bbc_radio_fourfm.m3u8',
      programme_id: null,
      vpid: null,
      expires_at: null,
    })

    const { resolver, deps } = await buildResolver({
      vpnConnected: false,
      vpnCountry: null,
      liveFeedDecision: { feed: 'uk', degraded: false, basis: 'timeout_recent_gb' },
    })

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))

    // Deterministic UK URL: no MediaSelector call, no cookie fetch.
    expect(t2LiveRadio).toHaveBeenCalledWith('bbc_radio_fourfm', 'Radio 4', undefined, 'uk', { skipMediaSelector: true })
    expect(deps.getCookieHeader).not.toHaveBeenCalled()
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', feed: 'uk', degraded: false, feed_basis: 'timeout_recent_gb' })
    expect(result.live_feed_basis).toBe('timeout_recent_gb')
    expect(deps.getVpnReadiness).not.toHaveBeenCalled()
  })

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('forceFeed ww (the play-failure fallback) resolves WW, degraded, naming the fallback, without consulting readiness', async () => {
    const { resolveLiveRadio: t2LiveRadio } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2LiveRadio).mockResolvedValueOnce({
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: 'https://example.invalid/ww/bbc_radio_fourfm.m3u8',
      programme_id: null,
      vpid: null,
      expires_at: null,
    })

    const { resolver, deps } = await buildResolver({
      liveFeedDecision: { feed: 'uk', degraded: false, basis: 'timeout_recent_gb' },
    })

    const { spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4', forceFeed: 'ww' }))

    expect(t2LiveRadio).toHaveBeenCalledWith('bbc_radio_fourfm', 'Radio 4', undefined, 'ww')
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', feed: 'ww', degraded: true, feed_basis: 'uk_play_failed' })
    expect(deps.getLiveFeedDecision).not.toHaveBeenCalled()
  })

  // spec: content-resolution/content-not-found-does-not-trigger-fallback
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

  it('propagates a 404 unknown_entity untouched when the episode_pid is not in the feed (bbc-episode-navigation)', async () => {
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockRejectedValueOnce(
      new ResolverError('unknown_entity', 404, "RSS feed for b006qshd has no episode 'm0zzzzzz'", undefined, 'unknown_episode'),
    )

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qshd',
      title: 'More or Less',
      href: '/sounds/brand/b006qshd',
      source: 'tier1',
    }

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate, episodePid: 'm0zzzzzz' }))

    // A definitive miss is not a tier failure: the spec ("Unknown pid is a
    // typed miss") wants 404 unknown_entity out the far end, not 422 tier_exhausted.
    const err = error as ResolverError
    expect(err.kind).toBe('unknown_entity')
    expect(err.status).toBe(404)
    expect(err.reason).toBe('unknown_episode')
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledWith('b006qshd', 'More or Less', 'm0zzzzzz')
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'unknown_episode' })
  })

  // spec: content-resolution/all-tiers-exhausted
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
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'unknown' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
  })

  it('tags spans[0] with the ResolverError.reason when resolvePodcast rejects with one', async () => {
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockRejectedValueOnce(
      new ResolverError('upstream_bad', 502, 'RSS body read failed', undefined, 'body_read_failed'),
    )

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qykl',
      title: 'Test Episode',
      href: '/sounds/play/b006qykl',
      source: 'tier1',
    }

    const { spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'body_read_failed' })
  })

  // The PRODUCTION shape of a tier1 candidate, which the two tests above do not
  // use: `toCandidate` in mergedSearch.ts builds every catalog candidate with
  // `href: /sounds/brand/<pid>`. So a real tier1 candidate carries a brand href
  // and would match BRAND_HREF_RE — the only thing keeping it off the brand
  // JSON path is the `source === 'tier1'` early return. Assert that, rather
  // than trusting the read of the code: a tier1 candidate has an RSS feed and
  // must play from it, not from a Programmes lookup.
  it('never consults the brand JSON path for a tier1 candidate with a brand href', async () => {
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
      href: '/sounds/brand/b006qykl',
      source: 'tier1',
    }

    const { result } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
    expect(result.tier).toBe('tier1')
    expect(resolvePodcast).toHaveBeenCalled()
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

  // spec: content-resolution/a-brand-candidate-plays-via-the-json-path-with-no-browser-call
  // spec: content-resolution/the-tier3-span-records-how-the-vpid-was-obtained
  it('resolves a brand candidate via the JSON path without touching the browser', async () => {
    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValueOnce({
      vpid: 'm002zhnw',
      episodePid: 'm002zhnx',
      title: 'PM — Episode',
    })

    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockResolvedValueOnce({
      tier: 'tier3',
      title: 'PM — Episode',
      stream_url: 'https://example.invalid/pm.m3u8',
      programme_id: null,
      vpid: 'm002zhnw',
      expires_at: '2026-05-30T00:00:00Z',
    })

    const { resolver, deps } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qskw',
      title: 'PM',
      href: '/sounds/brand/b006qskw',
      source: 'tier3',
    }

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(result.programme_id).toBe('b006qskw')
    expect(result.vpid).toBe('m002zhnw')

    expect(t2OnDemand).toHaveBeenCalledWith('m002zhnw', 'PM — Episode')
    expect(deps.getPage).not.toHaveBeenCalled()

    const { resolveOnDemand: vpidExtract } = await import('../../src/resolver/vpidExtraction.js')
    expect(vpidExtract).not.toHaveBeenCalled()

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', vpid_source: 'programmes_json' })
  })

  // Regression guard for a real defect: the brand lookup was originally awaited
  // BEFORE `withSpan` opened, so the span wrapped an empty callback and reported
  // dur_ms ≈ 0 — right stage, right outcome, right count, and completely blind
  // to what the new path actually costs, including the worst case where both
  // Programmes requests time out. Span shape assertions alone cannot catch that;
  // only timing can.
  it('measures the brand JSON lookup inside the tier3 span', async () => {
    const LOOKUP_MS = 40

    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    vi.mocked(resolveBrandEpisodeVpid).mockImplementationOnce(async () => {
      await new Promise(r => setTimeout(r, LOOKUP_MS))
      return { vpid: 'm002zhnw', episodePid: 'm002zhnx', title: 'PM — Episode' }
    })

    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockResolvedValueOnce({
      tier: 'tier3',
      title: 'PM — Episode',
      stream_url: 'https://example.invalid/pm.m3u8',
      programme_id: null,
      vpid: 'm002zhnw',
      expires_at: '2026-05-30T00:00:00Z',
    })

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qskw',
      title: 'PM',
      href: '/sounds/brand/b006qskw',
      source: 'tier3',
    }

    const { spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const tier3 = spans.find(s => s.stage === 'resolver.tier3')!
    // Deliberately loose lower bound — timer slack, not the exact duration, is
    // what makes this flaky; anything above ~0 proves the work was inside.
    expect(tier3.durMs).toBeGreaterThanOrEqual(LOOKUP_MS - 10)
  })

  // spec: content-resolution/no-playable-child-anywhere-falls-through-to-the-browser
  // spec: content-resolution/the-tier3-span-records-how-the-vpid-was-obtained
  it('falls through to browser extraction when the JSON path misses', async () => {
    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValueOnce(null)

    const { resolveOnDemand: vpidExtract } = await import('../../src/resolver/vpidExtraction.js')
    vi.mocked(vpidExtract).mockResolvedValueOnce({
      title: 'PM',
      id: 'm002zhnx',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m002zhnx',
    })

    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockResolvedValueOnce({
      tier: 'tier3',
      title: 'PM',
      stream_url: 'https://example.invalid/pm.m3u8',
      programme_id: null,
      vpid: 'b01b8xkp',
      expires_at: '2026-05-30T00:00:00Z',
    })

    const { resolver } = await buildResolver()

    const candidate: Candidate = {
      programme_id: 'b006qskw',
      title: 'PM',
      href: '/sounds/brand/b006qskw',
      source: 'tier3',
    }

    const { result, spans } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(result.tier).toBe('tier3')
    expect(result.vpid).toBe('b01b8xkp')

    expect(vpidExtract).toHaveBeenCalled()

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(spans[1].attrs).toMatchObject({ outcome: 'win', vpid_source: 'browser' })
  })

  it('never calls the JSON path for a non-brand candidate', async () => {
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

    const { result } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()

    expect(result.programme_id).toBe('m0028y0m')
  })

  it('resolves a brand candidate via JSON even when the browser is not ready', async () => {
    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValueOnce({
      vpid: 'm002zhnw',
      episodePid: 'm002zhnx',
      title: 'PM — Episode',
    })

    const { resolveOnDemand: t2OnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    vi.mocked(t2OnDemand).mockResolvedValueOnce({
      tier: 'tier3',
      title: 'PM — Episode',
      stream_url: 'https://example.invalid/pm.m3u8',
      programme_id: null,
      vpid: 'm002zhnw',
      expires_at: '2026-05-30T00:00:00Z',
    })

    const { resolver } = await buildResolver({ browserState: 'recovering' })

    const candidate: Candidate = {
      programme_id: 'b006qskw',
      title: 'PM',
      href: '/sounds/brand/b006qskw',
      source: 'tier3',
    }

    const { result } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    expect(result.programme_id).toBe('b006qskw')
  })

  // spec: content-resolution-service/browser-is-unavailable-and-tier-3-is-blocked
  it('returns browser_unavailable when getBrowserStatus is not ready', async () => {
    const { resolver } = await buildResolver({ browserState: 'recovering' })

    const candidate: Candidate = {
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
      source: 'tier3',
    }

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_candidate', candidate }))

    const err = error as { kind?: string; status?: number; tried?: Array<{ tier: string }> }
    expect(err.kind).toBe('browser_unavailable')
    expect(err.status).toBe(503)
    expect(err.tried).toBeUndefined()
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(spans[1].ok).toBe(false)
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'browser_unavailable' })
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

  // spec: podcasts/curated-catalog-miss-does-not-404
  // spec: content-resolution/content-not-found-does-not-trigger-fallback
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

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'unknown programme' }))

    const err = error as { kind?: string; status?: number }
    expect(err.kind).toBe('unknown_entity')
    expect(err.status).toBe(404)
    // One tier1 + tier2 + tier3 span per cascade entry, even when the search
    // refuses (content-resolution "tier cascade spans uniformly").
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'no_candidates' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'no_candidates' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'no_candidates' })
  })

  // The VPN/browser gates run before any tier is attempted, but the
  // content-resolution spec wants one tier1 + one tier2 + one tier3 span for
  // every cascade entry regardless of which endpoint initiated it, so the
  // gate failures have to show up as three skips.
  it('emits tier1/tier2/tier3 skips with browser_unavailable when the browser is not ready', async () => {
    const { resolver } = await buildResolver({ browserState: 'recovering' })

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'Desert Island Discs' }))

    const err = error as { kind?: string; status?: number; tried?: unknown }
    expect(err.kind).toBe('browser_unavailable')
    expect(err.status).toBe(503)
    expect(err.tried).toBeUndefined()

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    for (const span of spans) {
      expect(span.attrs).toMatchObject({ outcome: 'skip', skip_reason: 'browser_unavailable' })
    }
  })

  // spec: content-resolution-service/a-readiness-timeout-shortly-after-a-good-uk-answer-does-not-degrade-live-radio
  // spec: content-resolution/a-transient-probe-timeout-after-a-recent-good-uk-answer-keeps-live-radio-on-the-uk-feed
  it('emits tier1/tier2/tier3 skips with vpn_unavailable when the VPN is not connected', async () => {
    const { resolver } = await buildResolver({ vpnConnected: false })

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'Desert Island Discs' }))

    const err = error as { kind?: string; status?: number; tried?: unknown }
    expect(err.kind).toBe('vpn_unavailable')
    expect(err.status).toBe(503)
    expect(err.tried).toBeUndefined()

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    for (const span of spans) {
      expect(span.attrs).toMatchObject({ outcome: 'skip', skip_reason: 'vpn_unavailable' })
    }
  })

  // Unlike live radio (which now degrades to the WW feed on a non-UK exit),
  // the search path still hard-gates on a UK exit.
  it('emits tier1/tier2/tier3 skips with vpn_unavailable when the VPN exit is not GB', async () => {
    const { resolver } = await buildResolver({ vpnCountry: 'US' })

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'Desert Island Discs' }))

    const err = error as { kind?: string; status?: number }
    expect(err.kind).toBe('vpn_unavailable')
    expect(err.status).toBe(503)

    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    for (const span of spans) {
      expect(span.attrs).toMatchObject({ outcome: 'skip', skip_reason: 'vpn_unavailable' })
    }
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
    expect(spans[2].attrs).not.toHaveProperty('miss_reason')
    expect(spans[2].ok).toBe(true)
  })

  // spec: content-resolution/network-proxy-failure-triggers-fallback
  it('marks tier3 as failed (ok:false, miss_reason search_failed, reason) when the browser search failed, and still returns tier1 candidates', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce({
      candidates: [
        { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl', source: 'tier1' },
      ],
      rankPathPre: 'merged',
      tier1Count: 1,
      tier3Count: 0,
      tier3BrandsProbed: 0,
      tier3BrandsPromoted: 0,
      shortCircuitedTier3: false,
      chosenProgrammeId: null,
      tier3Failure: 'geo-blocked',
    })

    const { resolver } = await buildResolver()

    const { result, spans } = await captureSpans(() => resolver.searchAudio('in our time'))

    expect(result.candidates.map(c => c.programme_id)).toEqual(['b006qykl'])
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'win' })
    expect(spans[2].ok).toBe(false)
    expect(spans[2].attrs).toMatchObject({ miss_reason: 'search_failed', error: 'geo-blocked' })
  })
})

// ── Relevance floor on the legacy auto-play search path ───────────────────────
//
// `.scratch/search-improvements/15-unknown-brand-resolved-200-once.md`: a
// nonsense query whose Sounds search returned fuzzy hits was served, because
// `pickBestCandidate` has no floor. These tests pin the floor.
describe('Resolver.resolveContent — audio_search relevance floor', () => {
  const PROMOTED_ROWS: Candidate[] = [
    { programme_id: 'b006qpgr', title: 'The Archers', href: '/sounds/brand/b006qpgr', source: 'tier1', score: 0 },
    { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1', score: 0 },
    { programme_id: 'b006qykl2', title: 'In Our Time', href: '/sounds/brand/b006qykl2', source: 'tier1', score: 0 },
    { programme_id: 'b006qshd', title: 'More or Less', href: '/sounds/brand/b006qshd', source: 'tier1', score: 0 },
  ]

  function mockMerged(candidates: Candidate[]) {
    return {
      candidates,
      rankPathPre: 'merged' as const,
      tier1Count: 0,
      tier3Count: 21,
      tier3BrandsProbed: 10,
      tier3BrandsPromoted: 4,
      shortCircuitedTier3: false,
      chosenProgrammeId: null,
    }
  }

  // spec: podcasts/curated-catalog-miss-does-not-404
  it('refuses with unknown_entity (404) when the best candidate shares no title token with the query', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged(PROMOTED_ROWS) as never)

    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')

    const { resolver } = await buildResolver()

    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'nonexistent-brand-12345-xyzzy' }))

    const err = error as { kind?: string; status?: number; message?: string }
    expect(err.kind).toBe('unknown_entity')
    expect(err.status).toBe(404)
    expect(err.message).toBe('No matching programme found for query: nonexistent-brand-12345-xyzzy')
    expect(vi.mocked(resolvePodcast)).not.toHaveBeenCalled()
    // The refusal still accounts for all three tiers — before the floor this
    // request reached resolveAudioByCandidate and emitted them; a 404 with no
    // spans would be a net loss of the very evidence the issue leans on.
    expect(spans.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'no_relevant_candidate' })
    expect(spans[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'no_relevant_candidate' })
    expect(spans[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'no_relevant_candidate' })
  })

  it('still serves a promoted brand whose title matches the query', async () => {
    const rows = PROMOTED_ROWS.map(c =>
      c.programme_id === 'b006qykl' ? { ...c, score: 1 } : c)
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged(rows) as never)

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
      resolver.resolveContent({ kind: 'audio_search', name: 'desert island discs' }))

    expect(result.tier).toBe('tier1')
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledWith('b006qykl', 'Desert Island Discs', undefined)
  })

  it('serves a candidate with no carried score whose title overlaps the query (defensive fallback — every real mergedAudioSearch row carries score)', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged([
      { programme_id: 'b006qshd', title: 'More or Less', href: '/sounds/brand/b006qshd', source: 'tier1' },
    ]) as never)

    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1',
      title: 'More or Less — Latest',
      stream_url: 'https://podcasts.files.bbci.co.uk/mol.mp3',
      programme_id: 'b006qshd',
      vpid: null,
      expires_at: null,
    })

    const { resolver } = await buildResolver()

    const { result } = await captureSpans(() =>
      resolver.resolveContent({ kind: 'audio_search', name: 'more or less' }))

    expect(result.tier).toBe('tier1')
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledWith('b006qshd', 'More or Less', undefined)
  })

  // ── Query-coverage floor (.scratch/search-improvements/17) ──────────────────
  // Every candidate here carries a score > 0, so the old `score <= 0` floor
  // would serve it: only the query-coverage floor can refuse these rows.
  function oneRow(title: string, programmeId = 'p000test'): Candidate[] {
    return [{ programme_id: programmeId, title, href: `/sounds/brand/${programmeId}`, source: 'tier1', score: 0.25 }]
  }

  async function serveOnce(title: string) {
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1', title: `${title} — Latest`, stream_url: 'https://podcasts.files.bbci.co.uk/x.mp3',
      programme_id: 'p000test', vpid: null, expires_at: null,
    })
    return vi.mocked(resolvePodcast)
  }

  it.each([
    // [query, title] — query coverage noted per row
    ['archers omnibus', 'The Archers'], // 1/2 = exactly the floor (0.5): must resolve
    ['the archers', 'The Archers'],
    ['more or less', 'More or Less'],
    ['today', 'Today'],
    ['in our time', 'In Our Time'],
    ['today', 'Farming Today'], // single-token query vs longer title: coverage 1.0
    // Resume shape: unit 1 sends the programme label, which resolves.
    ['In Our Time', 'In Our Time'],
  ])('resolves %j against the title %j (query coverage >= MIN_QUERY_COVERAGE)', async (query, title) => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged(oneRow(title)) as never)
    const resolvePodcast = await serveOnce(title)

    const { resolver } = await buildResolver()
    const { result } = await captureSpans(() => resolver.resolveContent({ kind: 'audio_search', name: query }))

    expect(result.tier).toBe('tier1')
    expect(resolvePodcast).toHaveBeenCalledWith('p000test', title, undefined)
  })

  it.each([
    // 4 query tokens, 1 shared ("brand"): coverage 0.25
    ['nonexistent-brand-12345-xyzzy', 'Fame Under Fire: Russell Brand on Trial'],
    // 3 query tokens, 1 shared: coverage 0.33, just under the floor
    ['brand zqxv xyzzy', 'Fame Under Fire: Russell Brand on Trial'],
    // Resume shape: the play-envelope title has coverage 3/9 against the
    // programme. This is why unit 1 (resume sends the programme label) had to
    // land before this floor.
    ['In Our Time — The Battle of Hastings and the Norman Conquest', 'In Our Time'],
  ])('refuses %j against the title %j with unknown_entity (query coverage below the floor)', async (query, title) => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged(oneRow(title)) as never)
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')

    const { resolver } = await buildResolver()
    const { error, spans } = await captureSpansAndError(() =>
      resolver.resolveContent({ kind: 'audio_search', name: query }))

    const err = error as { kind?: string; status?: number }
    expect(err.kind).toBe('unknown_entity')
    expect(err.status).toBe(404)
    expect(vi.mocked(resolvePodcast)).not.toHaveBeenCalled()
    expect(spans[0].attrs).toMatchObject({ outcome: 'miss', miss_reason: 'no_relevant_candidate' })
  })

  // The gate picks among the floor-passing candidates only, so it agrees with
  // the `relevance_gate` log line (which counts B as kept): the top symmetric
  // scorer A (score 1/3, coverage 1/3) fails the floor, B (score 2/7, coverage
  // 2/3) passes it and is served instead of a 404.
  it('serves the best floor-passing candidate when the top symmetric scorer fails the coverage floor', async () => {
    const { mergedAudioSearch } = await import('../../src/mergedSearch.js')
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(mockMerged([
      { programme_id: 'p000aaaa', title: 'Alpha', href: '/sounds/brand/p000aaaa', source: 'tier1', score: 0.33 },
      { programme_id: 'p000bbbb', title: 'Alpha Bravo Delta Echo Foxtrot Golf Hotel', href: '/sounds/brand/p000bbbb', source: 'tier1', score: 0.29 },
    ]) as never)
    const { resolvePodcast } = await import('../../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1', title: 'Alpha Bravo — Latest', stream_url: 'https://podcasts.files.bbci.co.uk/x.mp3',
      programme_id: 'p000bbbb', vpid: null, expires_at: null,
    })

    const { resolver } = await buildResolver()
    const { result } = await captureSpans(() => resolver.resolveContent({ kind: 'audio_search', name: 'alpha bravo charlie' }))

    expect(result.tier).toBe('tier1')
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledWith('p000bbbb', 'Alpha Bravo Delta Echo Foxtrot Golf Hotel', undefined)
  })
})
