import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'

/**
 * vm-service-health: the real `GET /health` route over the real vpn.ts, with
 * only `fetch` (BBC userinfo) and the browser/auth modules stubbed, so every
 * field of the vpn block (connected, detected_country, last_check, reason)
 * comes from the production readiness path rather than a mocked health module.
 */

vi.mock('../../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'ready', cdpPort: 9222 })),
}))
vi.mock('../../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: true, email: null })),
}))

import { registerHealthRoute } from '../../src/health.js'
import { clearVpnCache, PROBE_TIMEOUT_MS } from '../../src/vpn.js'

const ISO_8601 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/
const T0 = Date.parse('2026-11-23T10:00:00.000Z')

function userinfo(body: Record<string, string>) {
  return { ok: true, json: async () => body }
}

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

async function until(cond: () => boolean, deadlineMs = 2_000) {
  const end = performance.now() + deadlineMs
  while (!cond()) {
    if (performance.now() > end) throw new Error('condition not met before deadline')
    await new Promise(r => setImmediate(r))
  }
}

describe('vm-service-health /health vpn payload', () => {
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

  // spec: vm-service-health/service-is-healthy-with-vpn-connected
  it('reports connected GB with last_check and a running browser, HTTP 200', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(userinfo({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' })))

    const { status, body } = await getHealth()

    expect(status).toBe(200)
    expect(body.vpn).toEqual({ connected: true, detected_country: 'GB', last_check: new Date(T0).toISOString() })
    expect(body.vpn.last_check).toMatch(ISO_8601)
    expect(body.browser).toEqual({ running: true })
  })

  // spec: vm-service-health/service-is-reachable-but-vpn-is-disconnected
  it('reports disconnected with null country and last_check when the VPN is down and egress is blocked, HTTP 200', async () => {
    // The resolver shares gluetun's network namespace: with no active tunnel
    // gluetun's firewall blocks egress, so the userinfo fetch rejects.
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('fetch failed')))

    const { status, body } = await getHealth()

    expect(status).toBe(200)
    expect(body.vpn).toMatchObject({ connected: false, detected_country: null, last_check: new Date(T0).toISOString() })
    expect(body.vpn.last_check).toMatch(ISO_8601)
    expect(body.browser).toEqual({ running: true })
  })

  // spec: vm-service-health/vpn-status-check-times-out
  it('reports check_timeout with null country and last_check when the userinfo probe exceeds its timeout, HTTP 200', async () => {
    vi.useRealTimers()
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] })
    vi.setSystemTime(T0)
    let started = false
    vi.stubGlobal('fetch', vi.fn((_url: string, init: RequestInit) => new Promise((_resolve, reject) => {
      started = true
      init.signal!.addEventListener('abort', () => {
        reject(new DOMException('The operation was aborted.', 'AbortError'))
      })
    })))

    const pending = getHealth()
    await until(() => started)
    await vi.advanceTimersByTimeAsync(PROBE_TIMEOUT_MS)
    const { status, body } = await pending

    expect(status).toBe(200)
    expect(body.vpn).toEqual({
      connected: false,
      detected_country: null,
      last_check: new Date(T0).toISOString(),
      reason: 'check_timeout',
    })
  })

  // spec: vm-service-health/vpn-status-is-cached-with-timestamp
  it('serves a cached ISO-8601 last_check that reflects when the probe ran, bounded by TTL + poll + timeout', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(userinfo({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }))
      .mockResolvedValueOnce(userinfo({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }))
    vi.stubGlobal('fetch', fetchMock)

    const first = (await getHealth()).body.vpn.last_check
    expect(first).toMatch(ISO_8601)
    expect(first).toBe(new Date(T0).toISOString())

    // Within the 10 s TTL: no new probe, same timestamp.
    vi.setSystemTime(T0 + 5_000)
    expect((await getHealth()).body.vpn.last_check).toBe(first)
    expect(fetchMock).toHaveBeenCalledTimes(1)

    // Stale at a 15 s poll: the last known timestamp comes back at once
    // (age within TTL 10 s + P 15 s + timeout 5 s), refresh in background.
    const pollAt = T0 + 15_000
    vi.setSystemTime(pollAt)
    const stale = (await getHealth()).body.vpn.last_check
    expect(stale).toBe(first)
    expect(pollAt - Date.parse(stale)).toBeLessThanOrEqual(10_000 + 15_000 + 5_000)
    await until(() => fetchMock.mock.calls.length === 2)

    // The next read carries the refreshed verification time, so a caller can
    // tell from last_check how old the answer is.
    let refreshed = stale
    const end = performance.now() + 2_000
    while (refreshed === stale && performance.now() < end) {
      refreshed = (await getHealth()).body.vpn.last_check
    }
    expect(refreshed).toBe(new Date(pollAt).toISOString())
    expect(refreshed).toMatch(ISO_8601)
  })
})
