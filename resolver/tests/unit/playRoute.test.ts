/**
 * Route-level tests for `registerPlayRoute`. After the resolver-cascade
 * refactor the route's job is narrow: parse body → build ContentQuery →
 * call `resolver.resolveContent` → map `Resolved` to ContentRef and start
 * playback. Cascade behaviour itself is covered by
 * `tests/unit/resolverModule.test.ts`.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import { startTestServer } from '../helpers/server.js'
import type { Resolver, ContentQuery } from '../../src/resolver/index.js'
import { ResolverError, type Resolved } from '../../src/types.js'

// ── playback module mocks (the route still drives playback.startPlayback) ────

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'playing',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
  })),
  pausePlayback: vi.fn(async () => ({
    state: 'paused',
    title: 'Test Title',
    startedAt: new Date().toISOString(),
  })),
  unpausePlayback: vi.fn(async () => ({
    state: 'playing',
    title: 'Test Title',
    startedAt: new Date().toISOString(),
  })),
  stopPlayback: vi.fn(async () => ({
    state: 'idle',
    startedAt: new Date().toISOString(),
  })),
  getState: vi.fn(() => ({
    state: 'playing',
    title: 'Radio 4',
    source: 'tier2',
    startedAt: new Date().toISOString(),
  })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'Radio 4' ? 'bbc_radio_fourfm' : null),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
}))

// Real first-playing gate, wrapped so a test can see the timeout it was given.
vi.mock('../../src/firstPlaying.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/firstPlaying.js')>()
  return { ...actual, waitForPlayingOrError: vi.fn(actual.waitForPlayingOrError) }
})

vi.mock('../../src/schedules.js', () => ({
  fetchSchedule: vi.fn(),
}))

// ── Import after mocks ────────────────────────────────────────────────────────

import { startPlayback, getState as mockGetState } from '../../src/playback.js'
import { waitForPlayingOrError, FIRST_PLAYING_TIMEOUT_MS } from '../../src/firstPlaying.js'
import { OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS } from '../../src/liveFallbackBudget.js'

// ── Test helpers ──────────────────────────────────────────────────────────────

interface StubResolverOptions {
  resolveContent?: (q: ContentQuery) => Promise<Resolved>
  searchAudio?: (name: string) => Promise<any>
}

function makeResolver(opts: StubResolverOptions = {}): Resolver {
  return {
    resolveContent: vi.fn(opts.resolveContent ?? (async () => {
      throw new Error('resolveContent not stubbed for this test')
    })),
    searchAudio: vi.fn(opts.searchAudio ?? (async () => {
      throw new Error('searchAudio not stubbed for this test')
    })),
  }
}

async function makeServer(resolver: Resolver) {
  const app = Fastify()
  registerPlayRoute(app, { resolver })
  return startTestServer(app)
}

beforeEach(() => {
  vi.clearAllMocks()
  // First-playing gate needs advancing mediaTime — bump each call.
  let t = 0
  vi.mocked(mockGetState).mockImplementation(() => ({
    state: 'playing' as const,
    title: 'Radio 4',
    source: 'tier2',
    mediaTime: t += 1,
    startedAt: new Date().toISOString(),
  }))
})

// ── Tests ─────────────────────────────────────────────────────────────────────

describe('POST /play', () => {
  // spec: content-resolution-service/post-play-resolves-and-starts-playback-for-a-live-radio-request
  it('maps live_radio body to ContentQuery, calls resolver, formats response', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier2',
        title: 'Radio 4',
        stream_url: 'https://example.invalid/r4.m3u8',
        programme_id: null,
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('playing')
    expect(body.source).toBe('tier2')
    expect(body).not.toHaveProperty('stream_url')

    expect(resolver.resolveContent).toHaveBeenCalledWith({ kind: 'live_radio', name: 'Radio 4' })
    expect(startPlayback).toHaveBeenCalledWith(expect.objectContaining({
      url: 'https://example.invalid/r4.m3u8',
      title: 'Radio 4',
      tier: 'tier2',
      cookieRequired: false,
      stationId: 'bbc_radio_fourfm',
    }))

    await server.close()
  })

  it('maps audio body to audio_search ContentQuery', async () => {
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

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'audio', name: 'Desert Island Discs' }),
    })

    expect(response.status).toBe(200)
    expect(resolver.resolveContent).toHaveBeenCalledWith({ kind: 'audio_search', name: 'Desert Island Discs' })
    await server.close()
  })

  it('returns 400 for missing name field (Fastify schema validation)', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio' }),
    })
    expect(response.status).toBe(400)
    await server.close()
  })

  it('returns 400 for empty body', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })
    expect(response.status).toBe(400)
    await server.close()
  })

  it('strips stream_url from response payload (defence-in-depth)', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier2',
        title: 'Radio 4',
        stream_url: 'https://example.invalid/r4.m3u8',
        programme_id: null,
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })
    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body).not.toHaveProperty('stream_url')
    await server.close()
  })
})

describe('POST /play/chosen', () => {
  it('forwards the candidate to resolveContent and never sets cookieRequired (pc/cvid is anonymous)', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier3',
        title: 'Desert Island Discs',
        stream_url: 'https://example.invalid/did.m3u8',
        programme_id: 'm0028y0m',
        vpid: 'b01b8xkp',
        expires_at: '2026-05-30T00:00:00Z',
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'm0028y0m',
        title: 'Desert Island Discs',
        href: '/sounds/play/m0028y0m',
        source: 'tier3',
      }),
    })

    expect(response.status).toBe(200)
    expect(resolver.resolveContent).toHaveBeenCalledWith({
      kind: 'audio_candidate',
      candidate: {
        programme_id: 'm0028y0m',
        title: 'Desert Island Discs',
        href: '/sounds/play/m0028y0m',
        source: 'tier3',
      },
    })
    const startCall = vi.mocked(startPlayback).mock.calls[0]?.[0]
    expect(startCall).toMatchObject({ cookieRequired: false, tier: 'tier3' })

    await server.close()
  })
})

describe('POST /play/chosen — episode_pid', () => {
  it('threads episode_pid to the resolver and carries it into the ContentRef', async () => {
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

    const response = await fetch(`${server.baseUrl}/play/chosen`, {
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
    expect(startPlayback).toHaveBeenCalledWith(expect.objectContaining({
      url: 'https://podcasts.files.bbci.co.uk/mol-older.mp3',
      programmeId: 'b006qshd',
      episodePid: 'm001abcd',
    }))
    await server.close()
  })

  // spec: episode-navigation/unknown-pid-is-a-typed-miss
  it('returns 404 unknown_entity when the pid is not in the feed, and nothing plays', async () => {
    const resolver = makeResolver({
      resolveContent: async () => {
        throw new ResolverError('unknown_entity', 404, 'RSS feed for b006qshd has no episode m00zzzzz')
      },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/play/chosen`, {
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
    expect(startPlayback).not.toHaveBeenCalled()
    await server.close()
  })

  // Same shipped quirk as `/resolve/chosen`: Fastify strips unknown fields.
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
    const response = await fetch(`${server.baseUrl}/play/chosen`, {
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

  it('rejects a malformed episode_pid with 400', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/play/chosen`, {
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

describe('POST /pause', () => {
  it('returns 200 with state=paused', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/pause`, { method: 'POST' })
    expect(response.status).toBe(200)
    expect((await response.json()).state).toBe('paused')
    await server.close()
  })
})

describe('POST /stop', () => {
  it('returns 200 with state=idle', async () => {
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/stop`, { method: 'POST' })
    expect(response.status).toBe(200)
    expect((await response.json()).state).toBe('idle')
    await server.close()
  })
})

describe('on-demand identity carried into ContentRef', () => {
  it('carries programme_id and episode_pid from Resolved into the ContentRef', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'More or Less — Is every card shuffle unique?',
        stream_url: 'https://example.invalid/mol.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qshd',
        title: 'More or Less',
        href: '/programmes/b006qshd',
        source: 'tier1',
      }),
    })

    expect(response.status).toBe(200)
    expect(startPlayback).toHaveBeenCalledWith(expect.objectContaining({
      programmeId: 'b006qshd',
      episodePid: 'm001abcd',
    }))
    await server.close()
  })
})

describe('play responses carry on-demand identity', () => {
  // spec: episode-navigation/play-by-pid-selects-that-item
  it('POST /play/chosen by pid returns episode_pid and programme_id', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'Is every card shuffle unique?',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol-older.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => ({
      state: 'playing' as const,
      title: 'Is every card shuffle unique?',
      source: 'tier1',
      mediaTime: t += 1,
      programmeId: 'b006qshd',
      episodePid: 'm001abcd',
      startedAt: new Date().toISOString(),
    }) as any)
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play/chosen`, {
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
    expect(body.episode_pid).toBe('m001abcd')
    expect(body.programme_id).toBe('b006qshd')
    // Wire is snake_case; the internal camelCase names must not leak.
    expect(body).not.toHaveProperty('programmeId')
    expect(body).not.toHaveProperty('episodePid')
    await server.close()
  })

  it('POST /play for an on-demand item returns the identity', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'Is every card shuffle unique?',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => ({
      state: 'playing' as const,
      title: 'Is every card shuffle unique?',
      source: 'tier1',
      mediaTime: t += 1,
      programmeId: 'b006qshd',
      episodePid: 'm001abcd',
      startedAt: new Date().toISOString(),
    }) as any)
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'audio', name: 'More or Less' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.programme_id).toBe('b006qshd')
    expect(body.episode_pid).toBe('m001abcd')
    await server.close()
  })

  it('POST /play for live radio carries neither key', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier2',
        title: 'Radio 4',
        stream_url: 'https://example.invalid/r4.m3u8',
        programme_id: null,
        vpid: null,
        expires_at: null,
      }),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body).not.toHaveProperty('programme_id')
    expect(body).not.toHaveProperty('episode_pid')
    await server.close()
  })

  // The ContentRef this request was built from is the identity of the item
  // THIS response is about. `getState()` is shared mutable playback state and
  // may still describe the previous item (or be overwritten by an mpv event
  // mid-request), so it is only the fallback.
  it('prefers the request ContentRef over stale playback state', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'Is every card shuffle unique?',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    // Playback state still holds the PREVIOUS episode of another programme.
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => ({
      state: 'playing' as const,
      title: 'Something else',
      source: 'tier1',
      mediaTime: t += 1,
      programmeId: 'b006qykl',
      episodePid: 'm00stale',
      startedAt: new Date().toISOString(),
    }) as any)
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'audio', name: 'More or Less' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.programme_id).toBe('b006qshd')
    expect(body.episode_pid).toBe('m001abcd')
    await server.close()
  })

  // The fallback direction: playback state carries no identity at all (an
  // older mpv event ordering, or a state reset), so the ContentRef branch is
  // the only source.
  it('answers from the ContentRef when playback state has no identity', async () => {
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'Is every card shuffle unique?',
        stream_url: 'https://podcasts.files.bbci.co.uk/mol.mp3',
        programme_id: 'b006qshd',
        episode_pid: 'm001abcd',
        vpid: null,
        expires_at: null,
      }),
    })
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => ({
      state: 'playing' as const,
      title: 'Is every card shuffle unique?',
      source: 'tier1',
      mediaTime: t += 1,
      startedAt: new Date().toISOString(),
    }) as any)
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'audio', name: 'More or Less' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.programme_id).toBe('b006qshd')
    expect(body.episode_pid).toBe('m001abcd')
    await server.close()
  })
})

describe('GET /state', () => {
  it('returns 200 with current state', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'playing',
      title: 'Radio 4',
      source: 'tier2',
      mediaTime: 123.4,
      startedAt: new Date().toISOString(),
    } as any)
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/state`)
    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('playing')
    expect(body.title).toBe('Radio 4')
    expect(body).not.toHaveProperty('stream_url')
    await server.close()
  })

  // spec: episode-navigation/play-by-pid-selects-that-item
  it('exposes programme_id and episode_pid for an on-demand item', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'playing',
      title: 'More or Less — Is every card shuffle unique?',
      source: 'tier1',
      mediaTime: 840,
      duration: 1680,
      programmeId: 'b006qshd',
      episodePid: 'm001abcd',
      startedAt: new Date().toISOString(),
    } as any)
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/state`)
    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.programme_id).toBe('b006qshd')
    expect(body.episode_pid).toBe('m001abcd')
    // Wire is snake_case; the internal camelCase names must not leak.
    expect(body).not.toHaveProperty('programmeId')
    expect(body).not.toHaveProperty('episodePid')
    await server.close()
  })

  it('omits programme_id and episode_pid for live radio', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'playing',
      title: 'Radio 4',
      source: 'tier2',
      stationId: 'bbc_radio_fourfm',
      duration: null,
      startedAt: new Date().toISOString(),
    } as any)
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/state`)
    const body = await response.json()
    expect(body).not.toHaveProperty('programme_id')
    expect(body).not.toHaveProperty('episode_pid')
    expect(body.stationId).toBe('bbc_radio_fourfm')
    await server.close()
  })

  it('always returns 200 even when state is error', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'error',
      title: 'Radio 4',
      source: 'tier2',
      error: { code: -1, message: 'mpv exited unexpectedly' },
      startedAt: new Date().toISOString(),
    } as any)
    const server = await makeServer(makeResolver())
    const response = await fetch(`${server.baseUrl}/state`)
    expect(response.status).toBe(200)
    expect((await response.json()).state).toBe('error')
    await server.close()
  })
})

describe('error mapping', () => {
  // spec: content-resolution/all-tiers-exhausted
  it('maps ResolverError(tier_exhausted) to its status code and includes tried[]', async () => {
    const { ResolverError } = await import('../../src/types.js')
    const tried = [{ tier: 'tier2' as const, reason: 'MediaSelector down' }]
    const resolver = makeResolver({
      resolveContent: async () => {
        throw new ResolverError('tier_exhausted', 422, 'All tiers failed', tried)
      },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })
    expect(response.status).toBe(422)
    const body = await response.json()
    expect(body.error.kind).toBe('tier_exhausted')
    expect(body.error.tried).toEqual(tried)
    await server.close()
  })

  it('maps unknown errors to upstream_bad (502)', async () => {
    const resolver = makeResolver({
      resolveContent: async () => { throw new Error('something blew up') },
    })
    const server = await makeServer(resolver)
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })
    expect(response.status).toBe(502)
    expect((await response.json()).error.kind).toBe('upstream_bad')
    await server.close()
  })
})

// .scratch/bbc-live-stall-recovery/03: a UK feed chosen on the timeout
// override (not a fresh positive GB) is a bet that the exit is still UK. When
// it fails to reach first-playing, re-resolve on WW and play once rather than
// going silent. A fresh-GB UK failure keeps today's loud behaviour.
describe('POST /play — WW fallback after an override-UK play fails', () => {
  function liveResolved(feed: 'uk' | 'ww', basis?: string): Resolved {
    return {
      tier: 'tier2',
      title: 'Radio 4',
      stream_url: `https://example.invalid/${feed}/r4.m3u8`,
      programme_id: null,
      vpid: null,
      expires_at: null,
      ...(basis ? { live_feed_basis: basis as any } : {}),
    }
  }

  // The first startPlayback's mpv dies at once (state error); later ones advance.
  function failFirstPlay() {
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => {
      const plays = vi.mocked(startPlayback).mock.calls.length
      if (plays <= 1) return { state: 'error' as const, title: 'Radio 4', startedAt: 'x' } as any
      return { state: 'playing' as const, title: 'Radio 4', source: 'tier2', mediaTime: t += 1, startedAt: 'x' } as any
    })
  }

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('replays on WW once when the override-UK play fails first-playing', async () => {
    failFirstPlay()
    const resolver = makeResolver({
      resolveContent: async (q: ContentQuery) =>
        q.kind === 'live_radio' && q.forceFeed === 'ww' ? liveResolved('ww', 'uk_play_failed') : liveResolved('uk', 'timeout_recent_gb'),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })

    expect(response.status).toBe(200)
    expect((await response.json()).state).toBe('playing')
    expect(resolver.resolveContent).toHaveBeenNthCalledWith(1, { kind: 'live_radio', name: 'Radio 4' })
    expect(resolver.resolveContent).toHaveBeenNthCalledWith(2, { kind: 'live_radio', name: 'Radio 4', forceFeed: 'ww' })
    expect(resolver.resolveContent).toHaveBeenCalledTimes(2)
    expect(startPlayback).toHaveBeenCalledTimes(2)
    expect(vi.mocked(startPlayback).mock.calls[1][0]).toMatchObject({
      url: 'https://example.invalid/ww/r4.m3u8',
      stationId: 'bbc_radio_fourfm',
    })
    // Time budget: the UK attempt gets the shorter override cap, and /play
    // returns once WW has spawned instead of waiting on its first-playing.
    expect(vi.mocked(waitForPlayingOrError).mock.calls).toEqual([[OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS]])
    await server.close()
  })

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('does not fall back when a fresh-GB UK play fails (stays loud)', async () => {
    failFirstPlay()
    const resolver = makeResolver({ resolveContent: async () => liveResolved('uk', 'probe_gb') })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })

    expect(response.status).toBe(200)
    expect((await response.json()).state).toBe('error')
    expect(resolver.resolveContent).toHaveBeenCalledTimes(1)
    expect(startPlayback).toHaveBeenCalledTimes(1)
    // A fresh-GB UK play keeps the normal first-playing budget.
    expect(vi.mocked(waitForPlayingOrError).mock.calls).toEqual([[FIRST_PLAYING_TIMEOUT_MS]])
    await server.close()
  })

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('returns the WW spawn state without a further retry or first-playing wait', async () => {
    vi.mocked(mockGetState).mockImplementation(() => ({ state: 'error' as const, title: 'Radio 4', startedAt: 'x' }) as any)
    const spawned = async (ref: any) => ({ state: 'loading', title: ref.title, source: ref.source, startedAt: 'ww-start' }) as any
    vi.mocked(startPlayback).mockImplementationOnce(spawned).mockImplementationOnce(spawned)
    const resolver = makeResolver({
      resolveContent: async (q: ContentQuery) =>
        q.kind === 'live_radio' && q.forceFeed === 'ww' ? liveResolved('ww', 'uk_play_failed') : liveResolved('uk', 'timeout_recent_gb'),
    })
    const server = await makeServer(resolver)

    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'Radio 4' }),
    })

    const body = await response.json()
    expect(response.status).toBe(200)
    expect(body).toMatchObject({ state: 'loading', started_at: 'ww-start', source: 'tier2' })
    expect(startPlayback).toHaveBeenCalledTimes(2)
    expect(waitForPlayingOrError).toHaveBeenCalledTimes(1)
    await server.close()
  })
})
