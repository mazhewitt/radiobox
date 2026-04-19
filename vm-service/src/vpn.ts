import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

const execFileAsync = promisify(execFile)

const CACHE_TTL_MS = 10_000
const NORDVPN_TIMEOUT_MS = 5_000

export interface VpnReadiness {
  connected: boolean
  detected_country: string | null
  last_check: string
  reason?: 'check_timeout' | 'check_failed'
}

interface CacheEntry {
  value: VpnReadiness
  createdAtMs: number
}

let cache: CacheEntry | null = null

function normalizeCountry(raw: string | null): string | null {
  if (!raw) return null
  const normalized = raw.trim().toLowerCase()
  if (!normalized) return null

  if (normalized === 'united kingdom' || normalized === 'great britain' || normalized === 'uk') {
    return 'GB'
  }
  if (normalized.length === 2) {
    return normalized.toUpperCase()
  }

  return raw.trim()
}

function parseNordvpnStatus(stdout: string, checkedAtIso: string): VpnReadiness {
  const connected = /status:\s*connected/i.test(stdout)
  const countryMatch = stdout.match(/country:\s*([^\n\r]+)/i)
  const detectedCountry = normalizeCountry(countryMatch?.[1] ?? null)

  return {
    connected,
    detected_country: connected ? detectedCountry : null,
    last_check: checkedAtIso,
  }
}

async function checkNordvpnStatus(nowMs: number): Promise<VpnReadiness> {
  const checkedAtIso = new Date(nowMs).toISOString()
  try {
    const { stdout } = await execFileAsync('nordvpn', ['status'], {
      timeout: NORDVPN_TIMEOUT_MS,
      encoding: 'utf8',
      windowsHide: true,
    })
    return parseNordvpnStatus(stdout, checkedAtIso)
  } catch (err: any) {
    const timeout = err?.killed || err?.signal === 'SIGTERM' || err?.code === 'ETIMEDOUT'
    return {
      connected: false,
      detected_country: null,
      last_check: checkedAtIso,
      reason: timeout ? 'check_timeout' : 'check_failed',
    }
  }
}

export async function getVpnReadiness(nowMs = Date.now()): Promise<VpnReadiness> {
  if (cache && nowMs - cache.createdAtMs < CACHE_TTL_MS) {
    return cache.value
  }

  const value = await checkNordvpnStatus(nowMs)
  cache = { value, createdAtMs: nowMs }
  return value
}

export function clearVpnCache() {
  cache = null
}
