import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import { startTestServer } from '../helpers/server.js'

// ── Mocks ──────────────────────────────────────────────────────────────────────

// Mock playback module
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
}))

// Mock VPN
vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-04-27T12:00:00Z' })),
}))

// Mock browser
vi.mock('../../src/browser.js', () => ({
  getPage: vi.fn(async () => ({})),
  getContext: vi.fn(async () => ({ cookies: vi.fn(async () => [{ name: 'BBC-SESSION', value: 'abc' }]) })),
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

// Mock auth
vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
}))

// Mock catalog
vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null),
  resolvePodcastId: vi.fn((name: string) => name === 'in our time' ? 'b006qykl' : null),
}))

// Mock tiers
vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(async () => ({
    tier: 'tier1',
    title: 'in our time - episode',
    stream_url: 'https://podcasts.files.bbci.co.uk/p0xyz123.mp3',
    programme_id: 'b006qykl',
    vpid: null,
    expires_at: null,
  })),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(async () => ({
    tier: 'tier2',
    title: 'radio4',
    stream_url: 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
    programme_id: null,
    vpid: null,
    expires_at: null,
  })),
  resolveOnDemand: vi.fn(async () => ({
    tier: 'tier3',
    title: 'Desert Island Discs',
    stream_url: 'https://example.invalid/ondemand.m3u8',
    programme_id: null,
    vpid: 'b01b8xkp',
    expires_at: null,
  })),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => ([{
    programme_id: 'm0028y0m',
    title: 'Desert Island Discs',
    href: '/sounds/play/m0028y0m',
  }])),
  resolveOnDemand: vi.fn(async () => ({
    title: 'Desert Island Discs',
    id: 'm0028y0m',
    vpid: 'b01b8xkp',
    url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
  })),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

vi.mock('../../src/cookieJar.js', () => ({
  getCookieHeader: vi.fn(async () => 'BBC-SESSION=abc123'),
}))

// ── Import after mocks ─────────────────────────────────────────────────────────

import { startPlayback, getState as mockGetState } from '../../src/playback.js'
import { getCookieHeader } from '../../src/cookieJar.js'
import { resolveLiveRadio as mockResolveLiveRadio } from '../../src/tiers/tier2MediaSelector.js'

// ── Tests ──────────────────────────────────────────────────────────────────────

describe('POST /play', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    // The first-playing gate requires advancing playback-time, so each
    // getState() call returns a mediaTime that's bumped past the 0.5s threshold.
    let t = 0
    vi.mocked(mockGetState).mockImplementation(() => ({
      state: 'playing' as const,
      title: 'Radio 4',
      source: 'tier2',
      mediaTime: t += 1,
      startedAt: new Date().toISOString(),
    }))
  })

  async function makeServer() {
    const app = Fastify()
    registerPlayRoute(app)
    return startTestServer(app)
  }

  it('returns 200 with state, title, source on valid live_radio request', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('playing')
    expect(body.source).toBe('tier2')
    expect(body).not.toHaveProperty('stream_url')
    const startCall = vi.mocked(startPlayback).mock.calls[0]?.[0]
    expect(startCall).toMatchObject({
      url: expect.stringContaining('/hls/uk/'),
      // Live radio uses the UK Akamai HLS feed; IP eligibility alone is
      // sufficient — no Bearer JWT needed. We skip the cookie attach so
      // the full BBC cookie jar doesn't trip ffmpeg's overlong-headers guard.
      cookieRequired: false,
    })
    expect(getCookieHeader).toHaveBeenCalledWith('https://www.bbc.co.uk')
    expect(mockResolveLiveRadio).toHaveBeenCalledWith('bbc_radio_fourfm', 'radio4', 'BBC-SESSION=abc123')

    await server.close()
  })

  it('returns 400 for missing name field (Fastify schema validation)', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio' }),
    })

    expect(response.status).toBe(400)

    await server.close()
  })

  it('returns 400 for empty body (Fastify schema validation)', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })

    expect(response.status).toBe(400)

    await server.close()
  })

  it('strips stream_url from response even if it leaks through', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/play`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body).not.toHaveProperty('stream_url')

    await server.close()
  })

  it('does NOT attach cookies for tier3 chosen candidate (pc/cvid signed URLs are anonymous)', async () => {
    vi.mocked(startPlayback).mockResolvedValueOnce({
      state: 'playing' as const,
      title: 'Desert Island Discs',
      source: 'tier3',
      startedAt: new Date().toISOString(),
    })

    const server = await makeServer()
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
    // pc/cvid signed URLs are anonymous — cookieRequired must be false so mpv
    // doesn't get the BBC cookie jar (which the spec explicitly prohibits here).
    const startCall = vi.mocked(startPlayback).mock.calls[0]?.[0]
    expect(startCall).toHaveProperty('cookieRequired', false)

    await server.close()
  })
})

describe('POST /pause', () => {
  async function makeServer() {
    const app = Fastify()
    registerPlayRoute(app)
    return startTestServer(app)
  }

  it('returns 200 with state=paused on pause', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/pause`, {
      method: 'POST',
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('paused')

    await server.close()
  })
})

describe('POST /stop', () => {
  async function makeServer() {
    const app = Fastify()
    registerPlayRoute(app)
    return startTestServer(app)
  }

  it('returns 200 with state=idle when no playback active', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/stop`, {
      method: 'POST',
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('idle')

    await server.close()
  })
})

describe('GET /state', () => {
  async function makeServer() {
    const app = Fastify()
    registerPlayRoute(app)
    return startTestServer(app)
  }

  it('returns 200 with current state', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'playing',
      title: 'Radio 4',
      source: 'tier2',
      mediaTime: 123.4,
      startedAt: new Date().toISOString(),
    })

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/state`)

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('playing')
    expect(body.title).toBe('Radio 4')
    expect(body).not.toHaveProperty('stream_url')

    await server.close()
  })

  it('always returns 200 even when state is error', async () => {
    vi.mocked(mockGetState).mockReturnValue({
      state: 'error',
      title: 'Radio 4',
      source: 'tier2',
      error: { code: -1, message: 'mpv exited unexpectedly' },
      startedAt: new Date().toISOString(),
    })

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/state`)

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.state).toBe('error')

    await server.close()
  })
})
