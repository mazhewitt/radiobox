import type { FastifyInstance } from 'fastify'
import { getBrowserStatus } from './browser.js'
import { getLastKnownVpnReadiness } from './vpn.js'
import { getSessionInfo } from './auth.js'

export interface ServiceHealth {
  resolver: {
    running: boolean
    version: string
  }
  vpn: {
    connected: boolean
    detected_country: string | null
    last_check: string
    reason?: 'check_timeout' | 'check_failed'
  }
  browser: {
    running: boolean
    reason?: string
  }
  session: {
    authenticated: boolean
    email: string | null
  }
}

export async function getServiceHealth(): Promise<ServiceHealth> {
  const browser = getBrowserStatus()
  // Last known readiness, never a fresh probe inline: a slow probe must not
  // stall /health (.scratch/health-hangs-during-vpn-readiness-timeout/01).
  const vpn = await getLastKnownVpnReadiness()
  const session = getSessionInfo()

  return {
    resolver: {
      running: true,
      version: process.env.RADIOBOX_RESOLVER_VERSION ?? process.env.npm_package_version ?? 'unknown',
    },
    vpn: {
      connected: vpn.connected,
      detected_country: vpn.detected_country,
      last_check: vpn.last_check,
      ...(vpn.reason ? { reason: vpn.reason } : {}),
    },
    browser: {
      running: browser.state === 'ready',
      ...(browser.lastError ? { reason: browser.lastError } : {}),
    },
    session,
  }
}

/** Registers `GET /health`: always 200 while the process is alive; degraded
 *  VPN/browser state rides in the payload, never the status code. */
export function registerHealthRoute(app: FastifyInstance): void {
  app.get('/health', async () => getServiceHealth())
}
