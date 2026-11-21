/**
 * Unit tests for POST /seek route and seekPlayback logic.
 * Tasks 3.1–3.6 of playback-control-skip-volume.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import { makeStubResolver } from '../helpers/stubResolver.js'
import { startTestServer } from '../helpers/server.js'

// ── Mocks ──────────────────────────────────────────────────────────────────────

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
  unpausePlayback: vi.fn(async () => ({
    state: 'playing',
    title: 'Test Title',
    startedAt: new Date().toISOString(),
  })),
  seekPlayback: vi.fn(async () => ({ ok: true, positionS: 0 })),
  duckPlayback: vi.fn(async () => ({
    ducked: true,
    previous_volume_percent: 100,
    current_volume_percent: 50,
    delta_db: 20,
  })),
  restorePlayback: vi.fn(async () => ({
    restored: true,
    current_volume_percent: 100,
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

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-04-27T12:00:00Z' })),
}))

vi.mock('../../src/browser.js', () => ({
  getPage: vi.fn(async () => ({})),
  getContext: vi.fn(async () => ({ cookies: vi.fn(async () => [{ name: 'BBC-SESSION', value: 'abc' }]) })),
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
}))

vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null),
}))

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(async () => ({
    tier: 'tier1',
    title: 'in our time',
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
    stream_url: 'https://a.files.bbci.co.uk/ms6/live/example.m3u8',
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
  isBbcRelatedUrl: vi.fn(() => false),
}))

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(async () => ({ candidates: [] })),
}))

vi.mock('../../src/resolveRoute.js', () => ({
  scoreTitle: vi.fn(() => 1),
  ensureVpnReady: vi.fn(async () => {}),
}))

// ── Import after mocks ─────────────────────────────────────────────────────────

import { seekPlayback } from '../../src/playback.js'

// ── Helpers ────────────────────────────────────────────────────────────────────

async function makeServer() {
  const app = Fastify()
  registerPlayRoute(app, { resolver: makeStubResolver() })
  return startTestServer(app)
}

beforeEach(() => {
  vi.clearAllMocks()
  // Default: seek returns success
  vi.mocked(seekPlayback).mockResolvedValue({ ok: true, positionS: 0 })
})

// ── Task 3.1: Route exists and validates body shape ────────────────────────────

describe('POST /seek — body validation (task 3.1)', () => {
  it('returns 400 when position_s is missing', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ mode: 'relative_back_from_live' }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('returns 400 when position_s is negative', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: -1 }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('returns 400 when mode is not a recognised enum value', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 10, mode: 'absolute' }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('accepts body with position_s only (absolute mode default)', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 0 }),
    })
    expect(res.status).toBe(200)
    await server.close()
  })

  it('accepts body with position_s and mode=relative_back_from_live', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, rewoundS: 3000 })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 3000, mode: 'relative_back_from_live' }),
    })
    expect(res.status).toBe(200)
    await server.close()
  })
})

// ── Task 3.4: HTTP 409 when idle/stopped ───────────────────────────────────────

describe('POST /seek — no active playback (task 3.4)', () => {
  it('returns 409 with no_active_playback when seekPlayback reports no playback', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({
      ok: false,
      error: { kind: 'no_active_playback' as const },
    })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 0 }),
    })
    expect(res.status).toBe(409)
    const body = await res.json()
    expect(body.ok).toBe(false)
    expect(body.error.kind).toBe('no_active_playback')
    await server.close()
  })
})

// ── Task 3.5: Seek outcomes ────────────────────────────────────────────────────

describe('POST /seek — success responses (tasks 3.2, 3.5)', () => {
  // spec: playback/post-seek-with-absolute-position-0-on-an-on-demand-episode
  it('absolute seek to 0 returns HTTP 200 with ok=true and position_s', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, positionS: 0 })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 0 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.ok).toBe(true)
    expect(body.position_s).toBe(0)

    expect(vi.mocked(seekPlayback)).toHaveBeenCalledWith(0, 'absolute', undefined)
    await server.close()
  })

  it('relative seek within buffer returns HTTP 200 with ok=true and rewound_s', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, rewoundS: 3000 })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 3000, mode: 'relative_back_from_live' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.ok).toBe(true)
    expect(body.rewound_s).toBe(3000)

    expect(vi.mocked(seekPlayback)).toHaveBeenCalledWith(3000, 'relative_back_from_live', undefined)
    await server.close()
  })
})

// ── Task 3.3: Out-of-buffer detection ─────────────────────────────────────────

describe('POST /seek — seek_out_of_buffer (task 3.3)', () => {
  it('returns HTTP 200 with ok=false and seek_out_of_buffer error when past buffer', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({
      ok: false,
      error: { kind: 'seek_out_of_buffer' as const, bufferedS: 2000 },
    })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ position_s: 5000, mode: 'relative_back_from_live' }),
    })
    // seek_out_of_buffer is HTTP 200 per spec (not a server error)
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.ok).toBe(false)
    expect(body.error.kind).toBe('seek_out_of_buffer')
    expect(body.error.buffered_s).toBe(2000)
    await server.close()
  })
})

// ── add-time-based-seek: relative_on_demand wire mapping ────────────────────────

describe('POST /seek — relative_on_demand (add-time-based-seek)', () => {
  it('accepts delta_s and forwards it to seekPlayback as the third arg', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, positionS: 120, clamped: null })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: -180, mode: 'relative_on_demand' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.ok).toBe(true)
    expect(body.position_s).toBe(120)
    expect(body.clamped).toBeNull()
    expect(vi.mocked(seekPlayback)).toHaveBeenCalledWith(undefined, 'relative_on_demand', -180)
    await server.close()
  })

  it('returns 400 when delta_s is missing on relative_on_demand', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ mode: 'relative_on_demand' }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('returns 409 wrong_kind when seekPlayback reports wrong_kind', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({
      ok: false,
      error: { kind: 'wrong_kind', expected: 'on_demand' },
    })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 60, mode: 'relative_on_demand' }),
    })
    expect(res.status).toBe(409)
    const body = await res.json()
    expect(body.ok).toBe(false)
    expect(body.error.kind).toBe('wrong_kind')
    expect(body.error.expected).toBe('on_demand')
    await server.close()
  })

  it('surfaces clamped="end" in the response', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, positionS: 1800, clamped: 'end' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 9999, mode: 'relative_on_demand' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.clamped).toBe('end')
    await server.close()
  })
})

describe('POST /seek — relative_within_buffer (add-time-based-seek)', () => {
  it('forwards positive delta_s and surfaces status="seeked"', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, status: 'seeked', positionS: 360 })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 60, mode: 'relative_within_buffer' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.status).toBe('seeked')
    expect(body.position_s).toBe(360)
    expect(vi.mocked(seekPlayback)).toHaveBeenCalledWith(undefined, 'relative_within_buffer', 60)
    await server.close()
  })

  it('surfaces status="at_live_edge" on forward at edge', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, status: 'at_live_edge' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 60, mode: 'relative_within_buffer' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.status).toBe('at_live_edge')
    await server.close()
  })

  it('surfaces status="swapped_to_live" when forward seek crosses the edge', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, status: 'swapped_to_live' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 600, mode: 'relative_within_buffer' }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.status).toBe('swapped_to_live')
    await server.close()
  })

  it('returns 409 no_active_live_playback when not live', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({
      ok: false,
      error: { kind: 'no_active_live_playback' },
    })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/seek`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_s: 60, mode: 'relative_within_buffer' }),
    })
    expect(res.status).toBe(409)
    await server.close()
  })
})

// ── Task 3.6: Concurrent seek + pause invariant ────────────────────────────────

describe('concurrent seek + pause (task 3.6)', () => {
  it('fire seekPlayback and pausePlayback simultaneously via /seek and /pause — both return coherent responses', async () => {
    vi.mocked(seekPlayback).mockResolvedValue({ ok: true, positionS: 0 })

    const server = await makeServer()

    const [seekRes, pauseRes] = await Promise.all([
      fetch(`${server.baseUrl}/seek`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ position_s: 0 }),
      }),
      fetch(`${server.baseUrl}/pause`, { method: 'POST' }),
    ])

    // Both should resolve without 5xx
    expect(seekRes.status).toBe(200)
    expect(pauseRes.status).toBe(200)

    const seekBody = await seekRes.json()
    const pauseBody = await pauseRes.json()

    // Seek result is coherent (ok:true)
    expect(seekBody.ok).toBe(true)

    // Pause result is coherent (has a state)
    expect(pauseBody.state).toBeDefined()

    await server.close()
  })
})
