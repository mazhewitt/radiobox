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

// ── periodic readiness line ──────────────────────────────────────────────────
//
// Readiness above is computed ON DEMAND only, which is why a BBC-blacklisted
// exit was invisible for 7.5 hours on 2026-08-06
// (.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md): `/health` knew
// the whole time, but nothing periodically wrote that knowledge anywhere an
// alert could see it. This emitter writes one structured line per interval so
// Grafana can fire BEFORE anyone speaks to the box, and so the two known
// failure modes are distinguishable in Loki:
//
//   connected:false, detected_country:"GB"  → exit IP re-scored by BBC
//   connected:false, detected_country:null  → tunnel/auth down or check failed
//
// Cost note: the readiness cache TTL is 10 s, so at the default 60 s interval
// every tick performs one real `bbc.co.uk/userinfo` request. This rides on top
// of an already-continuous live poll: the resolver Quadlet's HealthCmd hits
// `/health` every 15 s and `getServiceHealth` calls `getVpnReadiness`
// unconditionally, so the cache is forced stale ~4×/min today regardless of
// this emitter. The emitter adds ~1 request/min to that (accepted 2026-09-20,
// critic review of degradation-alerts) in exchange for a line Loki can alert
// on even if the healthcheck stops; a cached-only emitter would have nothing
// to say exactly when nobody is listening. Set
// RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS=0 to disable.

const DEFAULT_READINESS_LOG_INTERVAL_MS = 60_000

export interface ReadinessLog {
  info(obj: object, msg?: string): void
}

export interface VpnReadinessLogHandle {
  stop(): void
}

export function readinessLogIntervalMs(env: NodeJS.ProcessEnv = process.env): number {
  const raw = env.RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS
  if (raw === undefined || raw.trim() === '') return DEFAULT_READINESS_LOG_INTERVAL_MS
  const parsed = Number(raw)
  // Garbage must not silently disable the only proactive geo-block detector.
  if (!Number.isFinite(parsed) || parsed < 0) return DEFAULT_READINESS_LOG_INTERVAL_MS
  return parsed
}

export function startVpnReadinessLog(
  log: ReadinessLog,
  opts: { intervalMs?: number; getReadiness?: () => Promise<VpnReadiness> } = {},
): VpnReadinessLogHandle | null {
  const intervalMs = opts.intervalMs ?? readinessLogIntervalMs()
  if (intervalMs <= 0) return null

  const read = opts.getReadiness ?? (() => getVpnReadiness())

  const timer = setInterval(() => {
    void (async () => {
      try {
        const readiness = await read()
        log.info({
          msg: 'vpn readiness',
          connected: readiness.connected,
          detected_country: readiness.detected_country,
          reason: readiness.reason ?? null,
        })
      } catch {
        // A failed check is itself a readiness fact, but `checkVpnReadiness`
        // already turns every failure into a value — anything thrown past it
        // is unexpected. Swallow it: this timer must outlive transient errors,
        // because a dead emitter reads like a healthy exit.
      }
    })()
  }, intervalMs)

  // The resolver's shutdown and the test runner must not be held open by a
  // background observability timer.
  timer.unref?.()

  return { stop: () => clearInterval(timer) }
}
