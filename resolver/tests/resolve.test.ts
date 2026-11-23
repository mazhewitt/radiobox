/**
 * Route-level tests for `registerResolveRoute`. After the resolver-cascade
 * refactor the route's job is narrow: parse body → build ContentQuery → call
 * `resolver.resolveContent` (or `searchAudio`) → format response. Cascade
 * behaviour itself is covered by `tests/unit/resolverModule.test.ts`.
 *
 * `scoreTitle` unit tests moved to `tests/unit/candidatePick.test.ts`.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerResolveRoute } from '../src/resolveRoute.js'
import { startTestServer } from './helpers/server.js'
import { ResolverError } from '../src/types.js'
import type { Resolver, ContentQuery } from '../src/resolver/index.js'
import type { Resolved } from '../src/types.js'

vi.mock('../src/browser.js', () => ({
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

interface StubResolverOptions {
  resolveContent?: (q: ContentQuery) => Promise<Resolved>
  searchAudio?: (name: string) => Promise<any>
}

function makeResolver(opts: StubResolverOptions = {}): Resolver {
  return {
    resolveContent: vi.fn(opts.resolveContent ?? (async () => {
      throw new Error('resolveContent not stubbed')
    })),
    searchAudio: vi.fn(opts.searchAudio ?? (async () => {
      throw new Error('searchAudio not stubbed')
    })),
  }
}

async function makeServer(resolver: Resolver) {
  const app = Fastify()
  registerResolveRoute(app, { resolver })
  return startTestServer(app)
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('POST /resolve', () => {
  it('maps live_radio body to ContentQuery and formats the success response', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier2',
        title: 'Radio 4',
        stream_url: 'https://a.files.bbci.co.uk/bbc_radio_fourfm.mpd',
        programme_id: null,
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.tier).toBe('tier2')
    expect(body.stream_url).toContain('/bbc_radio_fourfm.mpd')
    expect(body.programme_id).toBeNull()
    expect(body.vpid).toBeNull()
    expect(body.expires_at).toBeNull()

    expect(resolver.resolveContent).toHaveBeenCalledWith({ kind: 'live_radio', name: 'radio4' })

    await server.close()
  })

  it('maps kind=audio body to audio_search ContentQuery', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'Desert Island Discs',
        stream_url: 'https://podcasts.files.bbci.co.uk/x.mp3',
        programme_id: 'b006qykl',
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'audio', name: 'Desert Island Discs' }),
    })

    expect(response.status).toBe(200)
    expect(resolver.resolveContent).toHaveBeenCalledWith({ kind: 'audio_search', name: 'Desert Island Discs' })
    await server.close()
  })

  it('returns 400 for missing required field', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio' }),
    })
    expect(response.status).toBe(400)
    const body = await response.json()
    expect(body.message).toContain('must have required property')
    await server.close()
  })

  it('maps ResolverError(vpn_unavailable) to its status (503)', async () => {
    const resolver = makeResolver({
      resolveContent: async () => {
        throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
      },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })
    expect(response.status).toBe(503)
    expect((await response.json()).error.kind).toBe('vpn_unavailable')
    await server.close()
  })

  it('maps unknown errors to upstream_bad (502)', async () => {
    const resolver = makeResolver({
      resolveContent: async () => { throw new Error('something blew up') },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })
    expect(response.status).toBe(502)
    expect((await response.json()).error.kind).toBe('upstream_bad')
    await server.close()
  })
})

describe('POST /resolve/chosen', () => {
  it('forwards the candidate to resolveContent and formats the response', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'In Our Time',
        stream_url: 'https://podcasts.files.bbci.co.uk/iot.mp3',
        programme_id: 'b006qykl',
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qykl',
        title: 'In Our Time',
        href: '/sounds/brand/b006qykl',
        source: 'tier1',
      }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.tier).toBe('tier1')
    expect(body.programme_id).toBe('b006qykl')
    expect(resolver.resolveContent).toHaveBeenCalledWith({
      kind: 'audio_candidate',
      candidate: {
        programme_id: 'b006qykl',
        title: 'In Our Time',
        href: '/sounds/brand/b006qykl',
        source: 'tier1',
      },
    })
    await server.close()
  })

  // spec: content-resolution-service/all-tiers-exhausted
  it('returns tier_exhausted with tried array when the resolver throws', async () => {
    const tried = [{ tier: 'tier1' as const, reason: 'rss failed' }]
    const resolver = makeResolver({
      resolveContent: async () => {
        throw new ResolverError('tier_exhausted', 422, 'Tier 1 RSS resolution failed', tried)
      },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qykl',
        title: 'In Our Time',
        href: '/sounds/brand/b006qykl',
        source: 'tier1',
      }),
    })
    expect(response.status).toBe(422)
    const body = await response.json()
    expect(body.error.kind).toBe('tier_exhausted')
    expect(body.error.tried).toEqual(tried)
    await server.close()
  })
})

describe('POST /resolve/chosen — episode_pid', () => {
  // spec: content-resolution-service/chosen-candidate-with-an-episode-pid-resolves-that-episode
  it('threads episode_pid to the resolver and returns that item', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'More or Less — Is every card shuffle unique?',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol-older.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
        episode_pid: 'm001abcd',
      }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.stream_url).toBe('https://podcasts.files.bbci.co.uk/mol-older.mp3')
    expect(body.episode_pid).toBe('m001abcd')
    // `episode_pid` is a query parameter, not part of the candidate identity:
    // it must be stripped off the candidate before the cascade sees it.
    expect(resolver.resolveContent).toHaveBeenCalledWith({
      kind: 'audio_candidate',
      candidate: {
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
      },
      episodePid: 'm001abcd',
    })
    await server.close()
  })

  it('returns 404 unknown_entity when the pid is not in the feed', async () => {
    const resolver = makeResolver({
      resolveContent: async () => {
        throw new ResolverError('unknown_entity', 404, 'RSS feed for b006qshd has no episode m00zzzzz')
      },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
        episode_pid: 'm00zzzzz',
      }),
    })
    expect(response.status).toBe(404)
    expect((await response.json()).error.kind).toBe('unknown_entity')
    await server.close()
  })

  // NB: Fastify's default ajv runs with `removeAdditional: true`, so
  // `additionalProperties: false` STRIPS unknown fields instead of rejecting
  // them. That is the shipped behaviour of both chosen-candidate routes and
  // the fold must not change it. (See the report: the spec scenario
  // "Chosen-candidate bodies reject unknown fields" describes a 400 that the
  // service has never returned.)
  // spec: content-resolution-service/chosen-candidate-bodies-reject-unknown-fields
  it('silently strips an unknown extra field rather than forwarding it', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'More or Less',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol.mp3',
        programme_id: 'b006qshd',
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
        nonsense: true,
      }),
    })
    expect(response.status).toBe(200)
    expect(resolver.resolveContent).toHaveBeenCalledWith({
      kind: 'audio_candidate',
      candidate: {
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
      },
    })
    await server.close()
  })

  // spec: content-resolution-service/chosen-candidate-bodies-reject-unknown-fields
  it('rejects a malformed episode_pid with 400', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
        episode_pid: 'NOT A PID',
      }),
    })
    expect(response.status).toBe(400)
    expect((await response.json()).code).toBe('FST_ERR_VALIDATION')
    await server.close()
  })
})

describe('POST /resolve/candidates', () => {
  // spec: content-resolution-service/candidate-listing-returns-ranked-input-candidates-without-choosing
  it('returns the candidate list from resolver.searchAudio', async () => {
    const resolver = makeResolver({
      searchAudio: async () => ({
        candidates: [
          { programme_id: 'm0028y0m', title: 'Desert Island Discs', href: '/sounds/play/m0028y0m', source: 'tier3' },
        ],
        rankPathPre: 'merged',
        tier1Count: 0,
        tier3Count: 1,
        tier3BrandsProbed: 0,
        tier3BrandsPromoted: 0,
        shortCircuitedTier3: false,
        chosenProgrammeId: null,
      }),
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/resolve/candidates`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name: 'Desert Island Discs' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.query).toBe('Desert Island Discs')
    expect(body.candidates).toHaveLength(1)
    expect(body.candidates[0]).toMatchObject({
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
    })
    expect(resolver.searchAudio).toHaveBeenCalledWith('Desert Island Discs')
    await server.close()
  })

  it('returns 400 when name is missing', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/resolve/candidates`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })
    expect(response.status).toBe(400)
    await server.close()
  })
})

describe('scoreTitle (now lives in resolver/candidatePick.ts)', () => {
  // Smoke-test that the lifted helper still returns the same scores it always
  // has. Cascade-level scoring assertions live in `resolverModule.test.ts`.
  let scoreTitle: (query: string, title: string) => number

  beforeEach(async () => {
    const mod = await import('../src/resolver/candidatePick.js')
    scoreTitle = mod.scoreTitle
  })

  it('returns 1.0 for identical normalised strings', () => {
    expect(scoreTitle('Desert Island Discs', 'Desert Island Discs')).toBe(1)
  })

  it('matches "the archers" against "The Archers" after stripping "the"', () => {
    expect(scoreTitle('the archers', 'The Archers')).toBe(1)
  })

  it('returns 0 for completely non-overlapping tokens', () => {
    expect(scoreTitle('in our time', 'Saturday Kitchen')).toBe(0)
  })

  it('partial overlap returns value between 0 and 1', () => {
    const s = scoreTitle('desert island music', 'Desert Island Discs')
    expect(s).toBeGreaterThan(0)
    expect(s).toBeLessThan(1)
  })

  // spec: content-resolution/single-token-exact-match-keeps-working
  it('short single-token query "pm" matches "PM"', () => {
    expect(scoreTitle('pm', 'PM')).toBe(1)
  })

  // Regression: episode-aware titles (72e20c3) can repeat a query word, e.g.
  // "Farming Today — 13/06/26 Farming Today This Week" contains "today" twice.
  // The score must never exceed 1, and must stay strictly below an exact-title
  // match, so a repeated word can't out-rank the genuine "Today" brand.
  it('never exceeds 1 when a query word repeats in the title', () => {
    expect(
      scoreTitle('today', 'Farming Today — 13/06/26 Farming Today This Week'),
    ).toBeLessThanOrEqual(1)
  })

  it('claims an exact-title match over a longer title that merely contains the query word', () => {
    const exact = scoreTitle('today', 'Today')
    const superset = scoreTitle('today', 'Farming Today — 13/06/26 Farming Today This Week')
    expect(exact).toBe(1)
    expect(superset).toBeLessThan(exact)
  })

  // ── Canonical scorer invariants (unify-candidate-scoring) ──────────────────

  it('is symmetric: min-coverage in both directions', () => {
    expect(scoreTitle('today', 'Farming Today')).toBe(0.5)
    expect(scoreTitle('Farming Today', 'today')).toBe(0.5)
  })

  // spec: content-resolution/mixed-script-title-cannot-be-auto-played-on-its-latin-token-alone
  it('is Unicode-aware: non-Latin title tokens survive and count against reverse coverage', () => {
    // ASCII-only normalisation used to delete "ज़िंदगी", turning this into an
    // "exact" 1.0 — the 2026-07-12 auto-play incident.
    expect(scoreTitle('the fit programme', 'FIT ज़िंदगी')).toBe(0.5)
  })

  it('caps a single-token query below the auto-play band against multi-token titles', () => {
    expect(scoreTitle('fit', 'FIT ज़िंदगी')).toBeLessThan(0.9)
    expect(scoreTitle('today', 'Today in Parliament')).toBeLessThan(0.9)
    // …but a single-token title that matches exactly still scores 1.0.
    expect(scoreTitle('pm', 'PM')).toBe(1)
  })
})

describe('pickBestCandidate — exact title beats repeated-word episode titles', () => {
  let pickBestCandidate: (query: string, candidates: Array<{ programme_id: string; title: string; href: string }>) => { programme_id: string } | null

  beforeEach(async () => {
    const mod = await import('../src/resolver/candidatePick.js')
    pickBestCandidate = mod.pickBestCandidate
  })

  // Mirrors the live "today" candidate list: the genuine "Today" brand sits
  // first, but an episode card repeats "Today" twice. Pre-fix the repeated
  // word inflated its overlap score above the exact match and it won.
  it('picks the exact "Today" brand, not "Farming Today … Farming Today"', () => {
    const candidates = [
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
      { programme_id: 'b006qj8q', title: 'Farming Today', href: '/sounds/brand/b006qj8q' },
      { programme_id: 'm002xnr3', title: 'Farming Today — 13/06/26 Farming Today This Week', href: '/sounds/play/m002xnr3' },
    ]
    expect(pickBestCandidate('today', candidates)?.programme_id).toBe('b006qj9z')
  })
})
