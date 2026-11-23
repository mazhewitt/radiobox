/**
 * Route tests for GET/POST /output/zone (pipewire-airplay-zones, task 4.3).
 * The zone module is mocked; this verifies HTTP shape: 200 get, 400 unknown
 * zone, 200 success, 503 unreachable.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import { startTestServer } from '../helpers/server.js'
import { makeStubResolver } from '../helpers/stubResolver.js'

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(), pausePlayback: vi.fn(), stopPlayback: vi.fn(),
  unpausePlayback: vi.fn(), seekPlayback: vi.fn(), duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  getState: vi.fn(() => ({ state: 'idle' })),
  initAudioOut: vi.fn(), initPlaybackDevice: vi.fn(),
}))

vi.mock('../../src/zone.js', () => ({
  isZone: (v: unknown) => v === 'kitchen' || v === 'living_room',
  getZoneInfo: vi.fn(() => ({ zone: 'kitchen', preference: 'kitchen', active: true })),
  setZone: vi.fn(),
  handleSpotifyPlayerEvent: vi.fn(),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB' })),
}))

import { getZoneInfo, setZone, handleSpotifyPlayerEvent } from '../../src/zone.js'

async function makeServer() {
  const app = Fastify()
  registerPlayRoute(app, { resolver: makeStubResolver() })
  return startTestServer(app)
}

beforeEach(() => vi.clearAllMocks())

describe('GET /output/zone', () => {
  // spec: speaker-zones/current-zone-is-queryable
  it('returns the current zone info', async () => {
    vi.mocked(getZoneInfo).mockReturnValue({ zone: 'living_room', preference: 'living_room', active: true })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`)
    expect(res.status).toBe(200)
    expect(await res.json()).toEqual({ zone: 'living_room', preference: 'living_room', active: true })
    await server.close()
  })

  // spec: speaker-zones/zone-query-when-pipewire-is-unavailable
  it('reports active:false when no sink is live (PipeWire unavailable)', async () => {
    vi.mocked(getZoneInfo).mockReturnValue({ zone: null, preference: 'kitchen', active: false })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`)
    expect(res.status).toBe(200)
    expect(await res.json()).toEqual({ zone: null, preference: 'kitchen', active: false })
    await server.close()
  })
})

describe('POST /output/zone', () => {
  it('rejects an unknown zone with 400', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ zone: 'bedroom' }),
    })
    expect(res.status).toBe(400)
    expect(vi.mocked(setZone)).not.toHaveBeenCalled()
    await server.close()
  })

  // spec: speaker-zones/unknown-zone-is-rejected
  it('rejects an unknown zone with a 400 validation envelope and leaves the zone unchanged', async () => {
    vi.mocked(getZoneInfo).mockReturnValue({ zone: 'kitchen', preference: 'kitchen', active: true })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ zone: 'bedroom' }),
    })
    expect(res.status).toBe(400)
    const body = await res.json()
    expect(body.error.kind).toBe('validation')
    expect(typeof body.error.message).toBe('string')
    expect(body.error.message.length).toBeGreaterThan(0)
    expect(vi.mocked(setZone)).not.toHaveBeenCalled()
    const after = await fetch(`${server.baseUrl}/output/zone`)
    expect((await after.json()).zone).toBe('kitchen')
    await server.close()
  })

  // spec: speaker-zones/post-sets-and-returns-the-new-zone
  it('returns 200 + new zone on success', async () => {
    vi.mocked(setZone).mockResolvedValue({ ok: true, zone: 'living_room' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ zone: 'living_room' }),
    })
    expect(res.status).toBe(200)
    expect(await res.json()).toEqual({ ok: true, zone: 'living_room' })
    expect(vi.mocked(setZone)).toHaveBeenCalledWith('living_room')
    await server.close()
  })

  it('returns 503 zone_unreachable when the Onkyo is unreachable', async () => {
    vi.mocked(setZone).mockResolvedValue({ ok: false, zone: 'kitchen', reason: 'unreachable' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ zone: 'living_room' }),
    })
    expect(res.status).toBe(503)
    const body = await res.json()
    expect(body.ok).toBe(false)
    expect(body.zone).toBe('kitchen')
    expect(body.error.kind).toBe('zone_unreachable')
    await server.close()
  })

  it('returns 503 pipewire_unavailable when there is no controller', async () => {
    vi.mocked(setZone).mockResolvedValue({ ok: false, zone: 'kitchen', reason: 'no_controller' })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/output/zone`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ zone: 'living_room' }),
    })
    expect(res.status).toBe(503)
    expect((await res.json()).error.kind).toBe('pipewire_unavailable')
    await server.close()
  })
})

describe('POST /spotify/event (librespot --onevent hook, task 4.13)', () => {
  it('forwards a player lifecycle event to the zone module', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/spotify/event`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ event: 'playing' }),
    })
    expect(res.status).toBe(200)
    expect(vi.mocked(handleSpotifyPlayerEvent)).toHaveBeenCalledWith('playing')
    await server.close()
  })

  it('ignores uninteresting events with 204 (the hook fires on every player event)', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/spotify/event`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ event: 'volume_changed' }),
    })
    expect(res.status).toBe(204)
    expect(vi.mocked(handleSpotifyPlayerEvent)).not.toHaveBeenCalled()
    await server.close()
  })

  it('rejects a missing/non-string event with 400', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/spotify/event`, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })
    expect(res.status).toBe(400)
    await server.close()
  })
})
