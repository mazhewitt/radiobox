import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'ready', cdpPort: 9222 })),
}))

vi.mock('../src/vpn.js', () => ({
  getLastKnownVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-04-27T12:00:00Z' })),
}))

vi.mock('../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: true, email: 'user@example.com' })),
}))

describe('getServiceHealth', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    process.env.RADIOBOX_RESOLVER_VERSION = 'test-version'
  })

  it('returns all-up health shape', async () => {
    const { getServiceHealth } = await import('../src/health.js')
    const health = await getServiceHealth()

    expect(health.resolver.running).toBe(true)
    expect(health.resolver.version).toBe('test-version')
    expect(health.vpn.connected).toBe(true)
    expect(health.browser.running).toBe(true)
    expect(health.session).toEqual({ authenticated: true, email: 'user@example.com' })
  })

  it('returns vpn-down state while keeping HTTP payload complete', async () => {
    const { getLastKnownVpnReadiness } = await import('../src/vpn.js')
    vi.mocked(getLastKnownVpnReadiness).mockResolvedValueOnce({
      connected: false,
      detected_country: null,
      last_check: '2026-04-27T12:00:00Z',
      reason: 'check_timeout',
    })

    const { getServiceHealth } = await import('../src/health.js')
    const health = await getServiceHealth()

    expect(health.vpn.connected).toBe(false)
    expect(health.vpn.reason).toBe('check_timeout')
    expect(health.browser.running).toBe(true)
  })

  // spec: vm-service-health/browser-process-has-crashed
  // spec: content-resolution-service/browser-is-unavailable-and-tier-3-is-blocked
  it('returns browser-down state with reason', async () => {
    const { getBrowserStatus } = await import('../src/browser.js')
    vi.mocked(getBrowserStatus).mockReturnValueOnce({ state: 'crashed', cdpPort: 9222, lastError: 'cdp disconnected' } as any)

    const { getServiceHealth } = await import('../src/health.js')
    const health = await getServiceHealth()

    expect(health.browser.running).toBe(false)
    expect(health.browser.reason).toContain('cdp disconnected')
  })

  it('returns unauthenticated session shape', async () => {
    const { getSessionInfo } = await import('../src/auth.js')
    vi.mocked(getSessionInfo).mockReturnValueOnce({ authenticated: false, email: null })

    const { getServiceHealth } = await import('../src/health.js')
    const health = await getServiceHealth()

    expect(health.session.authenticated).toBe(false)
    expect(health.session.email).toBeNull()
  })
})
