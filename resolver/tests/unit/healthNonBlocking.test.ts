import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

/**
 * `.scratch/health-hangs-during-vpn-readiness-timeout/01`: `/health` must not
 * await a slow readiness probe. It returns the last known readiness at once
 * and the refresh runs in the background. Uses the REAL vpn module with a
 * stubbed `fetch`, so the test fails if health.ts goes back to awaiting a
 * fresh check.
 */

vi.mock('../../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'ready', cdpPort: 9222 })),
}))
vi.mock('../../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: true, email: null })),
}))

import { getServiceHealth } from '../../src/health.js'
import { clearVpnCache } from '../../src/vpn.js'

describe('getServiceHealth does not block on a slow readiness probe', () => {
  beforeEach(() => {
    clearVpnCache()
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(Date.parse('2026-09-23T16:47:00.000Z'))
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    clearVpnCache()
  })

  // spec: content-resolution-service/a-slow-readiness-probe-does-not-stall-health
  it('returns the last known vpn block immediately while the refresh hangs, then reflects the refresh', async () => {
    let release: ((v: unknown) => void) | null = null
    const fetchMock = vi.fn()
      .mockResolvedValueOnce({ ok: true, json: async () => ({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }) })
      .mockImplementationOnce(() => new Promise(r => { release = r }))
    vi.stubGlobal('fetch', fetchMock)

    // First call, no cache: awaits the check (shape unchanged).
    expect((await getServiceHealth()).vpn).toMatchObject({ connected: true, detected_country: 'GB' })

    vi.setSystemTime(Date.now() + 11_000)
    const second = await Promise.race([
      getServiceHealth(),
      new Promise(resolve => setTimeout(() => resolve('blocked'), 200)),
    ])
    expect(second).not.toBe('blocked')
    expect((second as any).vpn).toMatchObject({ connected: true, detected_country: 'GB' })
    expect(fetchMock).toHaveBeenCalledTimes(2)

    release!({ ok: true, json: async () => ({ 'X-Country': 'us', 'X-Ip_is_uk_combined': 'no' }) })
    await new Promise(r => setTimeout(r, 0))
    expect((await getServiceHealth()).vpn).toMatchObject({ connected: false, detected_country: 'US' })
  })
})
