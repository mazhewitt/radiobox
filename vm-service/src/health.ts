import { getBrowserStatus } from './browser.js'
import { getVpnReadiness } from './vpn.js'

export interface ServiceHealth {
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
}

export async function getServiceHealth(): Promise<ServiceHealth> {
  const browser = getBrowserStatus()
  const vpn = await getVpnReadiness()

  return {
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
  }
}
