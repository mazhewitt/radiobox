/**
 * Unit tests for GET /schedules/:station_pid/:date route and fetchSchedule.
 * Task 7.x of playback-control-skip-volume.
 */
import Fastify, { type FastifyInstance } from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(),
  pausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  seekPlayback: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  setHostVolume: vi.fn(),
  getState: vi.fn(() => ({ state: 'idle' })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
}))

const vpnReadiness = vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-16T12:00:00Z' }))
vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: () => vpnReadiness(),
}))

vi.mock('../../src/browser.js', () => ({
  getPage: vi.fn(),
  getContext: vi.fn(),
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
  maybeScheduleBrowserRecovery: vi.fn(),
  scheduleBrowserRecoveryExit: vi.fn(),
}))
vi.mock('../../src/auth.js', () => ({ handleLoginRedirect: vi.fn() }))
vi.mock('../../src/catalog.js', () => ({ resolveStationId: vi.fn() }))
vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver.js', () => ({
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))
vi.mock('../../src/cookieJar.js', () => ({ getCookieHeader: vi.fn() }))

const fetchMock = vi.fn()
beforeEach(() => {
  vi.stubGlobal('fetch', fetchMock)
  fetchMock.mockReset()
  vpnReadiness.mockResolvedValue({ connected: true, detected_country: 'GB', last_check: '2026-05-16T12:00:00Z' })
})
afterEach(() => {
  vi.unstubAllGlobals()
})

function makeApp(): FastifyInstance {
  const app = Fastify()
  registerPlayRoute(app)
  return app
}

const samplePayload = {
  schedule: {
    day: {
      broadcasts: [
        {
          start: '2026-05-16T17:00:00Z',
          end: '2026-05-16T18:00:00Z',
          programme: {
            pid: 'm002ab12',
            display_titles: { title: 'PM' },
          },
        },
        {
          start: '2026-05-16T18:00:00Z',
          end: '2026-05-16T18:30:00Z',
          programme: {
            pid: 'm002ab13',
            display_titles: { title: 'Six O\'Clock News' },
          },
        },
      ],
    },
  },
}

describe('GET /schedules/:station_pid/:date — happy path', () => {
  it('returns programmes parsed from BBC schedule JSON with snake_case wire format', async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify(samplePayload), { status: 200 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.programmes).toHaveLength(2)
    expect(body.programmes[0]).toEqual({
      pid: 'm002ab12',
      title: 'PM',
      start_time: '2026-05-16T17:00:00Z',
      end_time: '2026-05-16T18:00:00Z',
    })
    expect(fetchMock).toHaveBeenCalledWith(
      'https://www.bbc.co.uk/schedules/bbc_radio_fourfm/2026-05-16.json',
      expect.objectContaining({ headers: { Accept: 'application/json' } }),
    )
    await app.close()
  })
})

describe('GET /schedules — validation', () => {
  it('rejects malformed station_pid with HTTP 400', async () => {
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/Not-A-Valid-Pid/2026-05-16' })
    expect(res.statusCode).toBe(400)
    expect(res.json().error.kind).toBe('validation')
    expect(fetchMock).not.toHaveBeenCalled()
    await app.close()
  })

  it('rejects malformed date with HTTP 400', async () => {
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/16-05-2026' })
    expect(res.statusCode).toBe(400)
    expect(fetchMock).not.toHaveBeenCalled()
    await app.close()
  })
})

describe('GET /schedules — VPN gating', () => {
  it('returns HTTP 503 when VPN is not UK-connected', async () => {
    vpnReadiness.mockResolvedValue({ connected: false, detected_country: null, last_check: 'now' })
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    expect(res.statusCode).toBe(503)
    expect(res.json().error.kind).toBe('vpn_unavailable')
    expect(fetchMock).not.toHaveBeenCalled()
    await app.close()
  })
})

describe('GET /schedules — BBC upstream errors', () => {
  it('returns HTTP 404 when BBC returns 404', async () => {
    fetchMock.mockResolvedValue(new Response('not found', { status: 404 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_unknown/2026-05-16' })
    expect(res.statusCode).toBe(404)
    expect(res.json().error.kind).toBe('unknown_entity')
    await app.close()
  })

  it('returns HTTP 502 when BBC returns 5xx', async () => {
    fetchMock.mockResolvedValue(new Response('internal error', { status: 500 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    expect(res.statusCode).toBe(502)
    expect(res.json().error.kind).toBe('upstream_bad')
    await app.close()
  })

  it('returns HTTP 502 when BBC returns malformed JSON', async () => {
    fetchMock.mockResolvedValue(new Response('not json', { status: 200 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    expect(res.statusCode).toBe(502)
    await app.close()
  })

  it('returns HTTP 502 when fetch throws (network failure)', async () => {
    fetchMock.mockRejectedValue(new Error('ECONNREFUSED'))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    expect(res.statusCode).toBe(502)
    await app.close()
  })
})

describe('GET /schedules — programme parsing edge cases', () => {
  it('skips broadcasts missing required fields', async () => {
    const partialPayload = {
      schedule: {
        day: {
          broadcasts: [
            { start: '2026-05-16T17:00:00Z', end: '2026-05-16T18:00:00Z', programme: { pid: 'm1', display_titles: { title: 'A' } } },
            { start: '2026-05-16T18:00:00Z' },
            { programme: { pid: 'm3', display_titles: { title: 'C' } } },
          ],
        },
      },
    }
    fetchMock.mockResolvedValue(new Response(JSON.stringify(partialPayload), { status: 200 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    const body = res.json()
    expect(body.programmes).toHaveLength(1)
    expect(body.programmes[0].pid).toBe('m1')
    await app.close()
  })

  it('returns empty programmes array when schedule.day.broadcasts is missing', async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ schedule: {} }), { status: 200 }))
    const app = makeApp()
    const res = await app.inject({ method: 'GET', url: '/schedules/bbc_radio_fourfm/2026-05-16' })
    const body = res.json()
    expect(body.programmes).toEqual([])
    await app.close()
  })
})
