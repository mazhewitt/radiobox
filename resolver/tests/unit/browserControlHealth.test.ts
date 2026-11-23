import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'

/**
 * browser-control /health scenarios through the real health.ts route and the
 * real vpn.ts readiness (BBC userinfo stubbed via `fetch`). Only the browser
 * handle and the auth session are doubled.
 */

const browserStatus = vi.hoisted(() => ({
  current: { state: 'ready', lastError: undefined } as { state: string; lastError?: string },
}))

vi.mock('../../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({
    state: browserStatus.current.state,
    ...(browserStatus.current.lastError ? { lastError: browserStatus.current.lastError } : {}),
  })),
}))
vi.mock('../../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: false, email: null })),
}))

import { registerHealthRoute } from '../../src/health.js'
import { clearVpnCache } from '../../src/vpn.js'

const CHECK_TIME = '2026-04-19T10:30:00.000Z'

function stubUkUserinfo() {
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
    ok: true, json: async () => ({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }),
  }))
}

async function getHealth() {
  const app = Fastify()
  registerHealthRoute(app)
  try {
    return await app.inject({ method: 'GET', url: '/health' })
  } finally {
    await app.close()
  }
}

describe('browser-control /health', () => {
  beforeEach(() => {
    clearVpnCache()
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(new Date(CHECK_TIME))
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    clearVpnCache()
  })

  // spec: browser-control/service-is-healthy-with-vpn-connected
  it('is healthy with VPN connected: vpn GB with last_check, browser running, 200', async () => {
    browserStatus.current = { state: 'ready' }
    stubUkUserinfo()

    const res = await getHealth()

    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.vpn).toEqual({ connected: true, detected_country: 'GB', last_check: CHECK_TIME })
    expect(body.browser).toEqual({ running: true })
  })

  // spec: browser-control/service-is-unhealthy-with-browser-crashed
  it('is unhealthy with browser crashed: browser running false with reason, vpn block present, 200', async () => {
    browserStatus.current = { state: 'crashed', lastError: 'chromium exited with signal SIGSEGV' }
    stubUkUserinfo()

    const res = await getHealth()

    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.browser).toEqual({ running: false, reason: 'chromium exited with signal SIGSEGV' })
    expect(body.vpn).toEqual({ connected: true, detected_country: 'GB', last_check: CHECK_TIME })
  })
})
