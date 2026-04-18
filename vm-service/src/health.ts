import { execSync } from 'node:child_process'
import { getBrowserStatus } from './browser.js'
import { getAuthState } from './auth.js'

export interface HealthStatus {
  status: 'ok' | 'degraded'
  browser: {
    state: string
    cdpPort: number
    binary: { path: string; version: string }
  }
  auth: {
    state: string
  }
  vpn: {
    state: 'up' | 'down' | 'unknown'
  }
}

function vpnStatus(): 'up' | 'down' | 'unknown' {
  try {
    if (process.platform === 'darwin') {
      // macOS: check for utun interfaces (WireGuard) or scutil for VPN
      const output = execSync('ifconfig | grep -c utun 2>/dev/null', { encoding: 'utf8' })
      return parseInt(output.trim(), 10) > 0 ? 'up' : 'down'
    } else {
      // Linux: check for wg0 interface
      const output = execSync('ip link show wg0 2>/dev/null', { encoding: 'utf8' })
      return output.includes('UNKNOWN') || output.includes('UP') ? 'up' : 'down'
    }
  } catch {
    return 'unknown'
  }
}

export function getHealth(): HealthStatus {
  const browser = getBrowserStatus()
  const auth = getAuthState()
  const vpn = vpnStatus()

  const status = browser.state === 'ready' ? 'ok' : 'degraded'

  return {
    status,
    browser: { state: browser.state, cdpPort: browser.cdpPort, binary: browser.binary },
    auth: { state: auth },
    vpn: { state: vpn },
  }
}
