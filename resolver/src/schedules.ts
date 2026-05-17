import { ResolverError } from './types.js'

const SCHEDULE_BASE = 'https://www.bbc.co.uk/schedules'

export interface Programme {
  pid: string
  title: string
  startTime: string // ISO 8601 UTC
  endTime: string   // ISO 8601 UTC
}

export interface Schedule {
  programmes: Programme[]
}

interface BbcBroadcast {
  pid?: string
  start?: string
  end?: string
  programme?: {
    pid?: string
    title?: string
    display_titles?: { title?: string }
  }
}

interface BbcSchedulesResponse {
  schedule?: { day?: { broadcasts?: BbcBroadcast[] } }
}

function parseProgrammes(payload: BbcSchedulesResponse): Programme[] {
  const broadcasts = payload?.schedule?.day?.broadcasts ?? []
  const out: Programme[] = []
  for (const b of broadcasts) {
    const pid = b.programme?.pid ?? b.pid
    const title = b.programme?.display_titles?.title ?? b.programme?.title
    const start = b.start
    const end = b.end
    if (!pid || !title || !start || !end) continue
    out.push({ pid, title, startTime: start, endTime: end })
  }
  return out
}

/**
 * Fetch the BBC schedule for a station on a given date.
 *
 * Outbound HTTP routes through the gluetun-shared netns automatically (the
 * resolver container is joined to gluetun for UK egress). Without that
 * routing BBC returns 404 for the schedule URL (geo-block). Caller MUST
 * have already verified VPN readiness via `ensureVpnReady`.
 */
export async function fetchSchedule(stationPid: string, date: string): Promise<Schedule> {
  const url = `${SCHEDULE_BASE}/${stationPid}/${date}.json`
  let response: Response
  try {
    response = await fetch(url, { headers: { Accept: 'application/json' } })
  } catch (err) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule fetch failed: ${err instanceof Error ? err.message : String(err)}`)
  }

  if (response.status === 404) {
    throw new ResolverError('unknown_entity', 404, `No schedule for ${stationPid} on ${date}`)
  }
  if (!response.ok) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule returned HTTP ${response.status} for ${stationPid}/${date}`)
  }

  let payload: BbcSchedulesResponse
  try {
    payload = (await response.json()) as BbcSchedulesResponse
  } catch (err) {
    throw new ResolverError('upstream_bad', 502, `BBC schedule returned malformed JSON for ${stationPid}/${date}: ${err instanceof Error ? err.message : String(err)}`)
  }

  return { programmes: parseProgrammes(payload) }
}
