import { ResolverError } from './types.js'

// BBC RMS broadcasts API. Returns the live + upcoming broadcasts for a
// service, paginated. The legacy /schedules/<pid>/<date>.json endpoint on
// www.bbc.co.uk is dead (returns 404 for all PIDs as of 2026-05-17). The
// RMS API is what bbc.co.uk/sounds itself uses under the hood; UK-gated
// like the rest of the BBC API surface — must go via gluetun.
const BROADCASTS_BASE = 'https://rms.api.bbc.co.uk/v2/broadcasts/poll'
// Limit covers a worst case where the user asks "restart" near the end of
// a programme strand — we need enough broadcasts on either side of "now"
// for the orchestrator's start_time<=now<end_time scan to find one. RMS
// returns 5 by default; 20 covers ~7-8 hours either way for Radio 4.
const BROADCASTS_LIMIT = 20

export interface Programme {
  pid: string
  title: string
  startTime: string // ISO 8601 UTC
  endTime: string   // ISO 8601 UTC
}

export interface Schedule {
  programmes: Programme[]
}

interface RmsBroadcastTitles {
  primary?: string
  secondary?: string
}

interface RmsBroadcast {
  id?: string
  start?: string
  end?: string
  titles?: RmsBroadcastTitles
}

interface RmsBroadcastsResponse {
  data?: RmsBroadcast[]
}

function parseProgrammes(payload: RmsBroadcastsResponse): Programme[] {
  const broadcasts = payload?.data ?? []
  const out: Programme[] = []
  for (const b of broadcasts) {
    const pid = b.id
    const title = b.titles?.primary
    const start = b.start
    const end = b.end
    if (!pid || !title || !start || !end) continue
    out.push({ pid, title, startTime: start, endTime: end })
  }
  return out
}

/**
 * Fetch BBC broadcasts (schedule) for a service. The `date` parameter is
 * accepted for spec parity with the orchestrator caller but is currently
 * unused — the RMS poll endpoint returns the rolling window of live +
 * upcoming broadcasts, not a date-keyed page. For the live-restart use case
 * this is what we want: the currently-airing programme is always in the
 * window. A future "show me yesterday's schedule" feature would need a
 * different endpoint.
 *
 * Outbound HTTP routes through the gluetun-shared netns automatically (the
 * resolver container is joined to gluetun for UK egress). Without that
 * routing BBC returns 404 (geo-block). Caller MUST have already verified
 * VPN readiness via `ensureVpnReady`.
 */
export async function fetchSchedule(stationPid: string, _date: string): Promise<Schedule> {
  const url = `${BROADCASTS_BASE}/${stationPid}?limit=${BROADCASTS_LIMIT}`
  let response: Response
  try {
    response = await fetch(url, { headers: { Accept: 'application/json' } })
  } catch (err) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule fetch failed: ${err instanceof Error ? err.message : String(err)}`)
  }

  if (response.status === 404) {
    throw new ResolverError('unknown_entity', 404, `No schedule for ${stationPid}`)
  }
  if (!response.ok) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule returned HTTP ${response.status} for ${stationPid}`)
  }

  let payload: RmsBroadcastsResponse
  try {
    payload = (await response.json()) as RmsBroadcastsResponse
  } catch (err) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule returned malformed JSON for ${stationPid}: ${err instanceof Error ? err.message : String(err)}`)
  }

  return { programmes: parseProgrammes(payload) }
}
