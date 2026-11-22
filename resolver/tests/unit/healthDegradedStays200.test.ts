import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

/**
 * A degraded-but-alive resolver (VPN down, headless browser down) must answer
 * the real `/health` route with HTTP 200, so the Quadlet HealthCmd — which
 * probes `/health`, not `/status` — passes and HealthOnFailure=kill never fires.
 * Uses the real health.ts route + real vpn.ts with a stubbed `fetch`.
 */

vi.mock('../../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'crashed', lastError: 'chromium exited' })),
}))
vi.mock('../../src/auth.js', () => ({
  getSessionInfo: vi.fn(() => ({ authenticated: false, email: null })),
}))

import { registerHealthRoute } from '../../src/health.js'
import { clearVpnCache } from '../../src/vpn.js'

const RESOLVER_UNIT = fileURLToPath(new URL(
  '../../../deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2',
  import.meta.url,
))

describe('VPN-degraded resolver is not restarted', () => {
  beforeEach(() => clearVpnCache())
  afterEach(() => { vi.unstubAllGlobals(); clearVpnCache() })

  // spec: container-self-healing/vpn-degraded-resolver-is-not-restarted
  it('/health returns 200 with degraded payload, and the healthcheck probes /health (kill only on failure)', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
      ok: true, json: async () => ({ 'X-Country': 'us', 'X-Ip_is_uk_combined': 'no' }),
    }))
    const app = Fastify()
    registerHealthRoute(app)
    const res = await app.inject({ method: 'GET', url: '/health' })
    await app.close()

    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.vpn.connected).toBe(false)
    expect(body.browser.running).toBe(false)

    // The probe that drives HealthOnFailure=kill is exactly this route.
    const cmd = readFileSync(RESOLVER_UNIT, 'utf8').split('\n').find(l => l.startsWith('HealthCmd='))!
    expect(cmd).toMatch(/^HealthCmd=curl -fsS\b.* http:\/\/127\.0\.0\.1:3000\/health$/)
    expect(cmd).not.toContain('/status')
    expect(readFileSync(RESOLVER_UNIT, 'utf8')).toMatch(/^HealthOnFailure=kill$/m)
  })
})
