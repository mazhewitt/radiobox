const CACHE_TTL_MS = 10_000
const COUNTRY_PROBE_TIMEOUT_MS = 5_000
const COUNTRY_ENDPOINTS = [
  'https://ifconfig.co/country-iso',
  'https://ipinfo.io/country',
] as const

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

async function fetchCountryCode(endpoint: string): Promise<string | null> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), COUNTRY_PROBE_TIMEOUT_MS)

  try {
    const response = await fetch(endpoint, {
      signal: controller.signal,
      headers: { 'user-agent': 'radiobox-resolver/0.1' },
    })

    if (!response.ok) {
      return null
    }

    const raw = await response.text()
    return normalizeCountry(raw)
  } finally {
    clearTimeout(timer)
  }
}

async function checkVpnReadiness(nowMs: number): Promise<VpnReadiness> {
  const checkedAtIso = new Date(nowMs).toISOString()
  for (const endpoint of COUNTRY_ENDPOINTS) {
    try {
      const country = await fetchCountryCode(endpoint)
      if (!country) {
        continue
      }

      return {
        connected: country === 'GB',
        detected_country: country,
        last_check: checkedAtIso,
      }
    } catch (error: any) {
      const timeout = error?.name === 'AbortError'
      if (timeout) {
        return {
          connected: false,
          detected_country: null,
          last_check: checkedAtIso,
          reason: 'check_timeout',
        }
      }
    }
  }

  return {
    connected: false,
    detected_country: null,
    last_check: checkedAtIso,
    reason: 'check_failed',
  }
}

export async function getVpnReadiness(nowMs = Date.now()): Promise<VpnReadiness> {
  if (cache && nowMs - cache.createdAtMs < CACHE_TTL_MS) {
    return cache.value
  }

  const value = await checkVpnReadiness(nowMs)
  cache = { value, createdAtMs: nowMs }
  return value
}

export function clearVpnCache() {
  cache = null
}
