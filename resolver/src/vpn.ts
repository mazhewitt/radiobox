const CACHE_TTL_MS = 10_000
const PROBE_TIMEOUT_MS = 5_000

// BBC userinfo is the load-bearing signal: X-Ip_is_uk_combined === "yes" is what
// the Sounds SPA itself uses to decide whether to serve UK content. A pure
// GeoIP check (ifconfig.co etc.) can disagree with BBC's combined IP score and
// mislead the operator about whether playback will actually work.
const USERINFO_ENDPOINT = 'https://www.bbc.co.uk/userinfo'

export interface VpnReadiness {
  connected: boolean
  detected_country: string | null
  last_check: string
  reason?: 'check_timeout' | 'check_failed'
}

interface UserInfoResponse {
  'X-Country'?: string
  'X-Ip_is_uk_combined'?: string
}

interface CacheEntry {
  value: VpnReadiness
  createdAtMs: number
}

let cache: CacheEntry | null = null

async function fetchUserInfo(): Promise<UserInfoResponse | null> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), PROBE_TIMEOUT_MS)

  try {
    const response = await fetch(USERINFO_ENDPOINT, {
      signal: controller.signal,
      headers: {
        'accept-language': 'en-GB,en;q=0.9',
        'user-agent': 'radiobox-resolver/0.1',
      },
    })

    if (!response.ok) {
      return null
    }

    return (await response.json()) as UserInfoResponse
  } finally {
    clearTimeout(timer)
  }
}

async function checkVpnReadiness(nowMs: number): Promise<VpnReadiness> {
  const checkedAtIso = new Date(nowMs).toISOString()

  try {
    const userinfo = await fetchUserInfo()
    if (!userinfo) {
      return { connected: false, detected_country: null, last_check: checkedAtIso, reason: 'check_failed' }
    }

    const detected_country = userinfo['X-Country']?.toUpperCase() ?? null
    const connected = userinfo['X-Ip_is_uk_combined']?.toLowerCase() === 'yes'

    return { connected, detected_country, last_check: checkedAtIso }
  } catch (error: any) {
    const reason = error?.name === 'AbortError' ? 'check_timeout' : 'check_failed'
    return { connected: false, detected_country: null, last_check: checkedAtIso, reason }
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
