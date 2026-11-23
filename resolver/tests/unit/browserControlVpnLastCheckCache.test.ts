import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'

/**
 * browser-control: `/health`'s `vpn.last_check` is the time of the cached
 * probe, served for 10 s, then served stale while a background refresh runs.
 * Real health.ts route and real vpn.ts cache; BBC userinfo stubbed via `fetch`,
 * the clock via faked `Date`. Only the browser handle and session are doubled.
 */

vi.mock('../../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
}))
vi.mock('../../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: false, email: null })),
}))

import { registerHealthRoute } from '../../src/health.js'
import { clearVpnCache } from '../../src/vpn.js'

const T0 = Date.parse('2026-04-19T10:30:00.000Z')

const ukUserinfo = () => ({ ok: true, json: async () => ({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }) })

async function getHealth() {
  const app = Fastify()
  registerHealthRoute(app)
  try {
    const res = await app.inject({ method: 'GET', url: '/health' })
    return { status: res.statusCode, body: res.json() }
  } finally {
    await app.close()
  }
}

async function pollUntil(cond: () => Promise<boolean>, deadlineMs = 5_000) {
  const end = performance.now() + deadlineMs
  while (performance.now() < end) {
    if (await cond()) return
    await new Promise(r => setTimeout(r, 5))
  }
  throw new Error('condition not met before deadline')
}

describe('/health vpn.last_check caching', () => {
  beforeEach(() => {
    clearVpnCache()
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(T0)
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    clearVpnCache()
  })

  // spec: browser-control/vpn-status-check-is-cached-with-timestamp
  it('reports last_check as the cached probe time, serves it stale with a background refresh, then advances', async () => {
    let release: ((v: unknown) => void) | null = null
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(ukUserinfo())
      .mockImplementationOnce(() => new Promise(r => { release = r }))
    vi.stubGlobal('fetch', fetchMock)

    // First call: response carries last_check = probe time.
    const first = await getHealth()
    expect(first.status).toBe(200)
    expect(first.body.vpn.last_check).toBe(new Date(T0).toISOString())
    expect(fetchMock).toHaveBeenCalledTimes(1)

    // Within the 10 s lifetime: cached, no new probe, same timestamp.
    vi.setSystemTime(T0 + 9_000)
    const cached = await getHealth()
    expect(cached.body.vpn.last_check).toBe(new Date(T0).toISOString())
    expect(fetchMock).toHaveBeenCalledTimes(1)

    // After an idle gap: answers at once with the cached value (timestamp older
    // than 10 s) while a background refresh is in flight.
    const later = T0 + 30_000
    vi.setSystemTime(later)
    const stale = await getHealth()
    expect(stale.status).toBe(200)
    expect(stale.body.vpn.last_check).toBe(new Date(T0).toISOString())
    expect(fetchMock).toHaveBeenCalledTimes(2)

    // Callers can compute the age from the timestamp to decide to re-check.
    const ageMs = Date.now() - Date.parse(stale.body.vpn.last_check)
    expect(ageMs).toBe(30_000)
    expect(ageMs).toBeGreaterThan(10_000)

    // Still in flight: another read keeps the old timestamp, no extra probe.
    expect((await getHealth()).body.vpn.last_check).toBe(new Date(T0).toISOString())
    expect(fetchMock).toHaveBeenCalledTimes(2)

    // Probe lands: last_check becomes the refresh's verification time.
    release!(ukUserinfo())
    await pollUntil(async () => (await getHealth()).body.vpn.last_check === new Date(later).toISOString())
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })
})
