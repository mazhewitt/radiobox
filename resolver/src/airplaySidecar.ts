/**
 * Client for the `radiobox-airplay` sidecar (pipewire-airplay-zones, task 2.8).
 *
 * The Onkyo is AirPlay-2-only — legacy RAOP is refused (feasibility gate
 * 2026-06-07, see `feasibility/OUTCOMES.md`), so the living-room sender is a
 * separate `pyatv` process, NOT a PipeWire RAOP sink. PipeWire writes PCM to a
 * pipe-sink FIFO and the sidecar streams that to the Onkyo over the AirPlay-2
 * HAP session. Because the AirPlay session lives in the sidecar (not the
 * PipeWire graph), the resolver asks the sidecar — not `wpctl`/`pw-dump` — for
 * living-room **reachability** and **volume** (design Decisions 5 & 7).
 *
 * Contract (small HTTP service, host-network on the Pi):
 *   GET  /status            → { reachable: bool, volume_percent: int|null }
 *   POST /volume {percent}   → { volume_percent: int }   (0–100, AirPlay scale)
 *   POST /session {action}   → { streaming: bool }       (start|stop lifecycle)
 *
 * The safe-max cap is enforced resolver-side (see hostVolume.ts) per the
 * playback spec; the sidecar applies whatever absolute percent it is given.
 *
 * The session lifecycle is what makes the Onkyo audible: `start` powers it on,
 * remembers its current input, switches to AirPlay, and begins reading the FIFO;
 * `stop` restores the remembered input and powers it off. The resolver drives
 * this from the zone switch (see zone.ts) — without it, content is retargeted
 * into a FIFO the sidecar never reads (silent living room).
 */

const SIDECAR_URL = (process.env.RADIOBOX_AIRPLAY_SIDECAR_URL ?? 'http://127.0.0.1:8730').replace(/\/$/, '')
const TIMEOUT_MS = Number(process.env.RADIOBOX_AIRPLAY_SIDECAR_TIMEOUT_MS ?? 2000)
// The session lifecycle (`/session start`) powers the Onkyo on over eISCP — PWR01,
// a short wait for the receiver to wake, then the input switch — which legitimately
// takes ~2.5s, far longer than a /status or /volume call. Give it its own budget so
// a living-room switch isn't aborted mid-power-on (observed on UTM: the 2s default
// aborted the start, failing the switch even though the sidecar completed it).
const SESSION_TIMEOUT_MS = Number(process.env.RADIOBOX_AIRPLAY_SIDECAR_SESSION_TIMEOUT_MS ?? 8000)

export interface AirplayStatus {
  /** mDNS-present AND an AirPlay session can be (or is) established. */
  reachable: boolean
  /** Current Onkyo volume on the AirPlay 0–100 scale, or null when unknown. */
  volumePercent: number | null
  /**
   * Whether the sidecar itself answered. False means `reachable` is NOT an
   * authoritative answer about the Onkyo — the sidecar is down or still booting
   * (task 4.12) — so callers deciding a fallback may retry briefly instead of
   * treating it as "Onkyo off".
   */
  sidecarUp: boolean
}

async function sidecarFetch(path: string, init?: RequestInit, timeoutMs: number = TIMEOUT_MS): Promise<Response> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  try {
    return await fetch(`${SIDECAR_URL}${path}`, { ...init, signal: controller.signal })
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Ask the sidecar whether the Onkyo is reachable and what its current volume
 * is. Any error (sidecar down, timeout, non-2xx) is reported as unreachable so
 * the zone logic can keep content in the kitchen rather than blocking.
 */
export async function getAirplayStatus(): Promise<AirplayStatus> {
  try {
    const res = await sidecarFetch('/status')
    if (!res.ok) return { reachable: false, volumePercent: null, sidecarUp: false }
    const body = (await res.json()) as { reachable?: unknown; volume_percent?: unknown }
    const vp = typeof body.volume_percent === 'number' ? body.volume_percent : null
    return { reachable: body.reachable === true, volumePercent: vp, sidecarUp: true }
  } catch {
    return { reachable: false, volumePercent: null, sidecarUp: false }
  }
}

/**
 * Set the Onkyo's AirPlay volume to an absolute 0–100 percent and return the
 * sidecar's observed post-set value. The caller is responsible for applying the
 * safe-max cap before calling this. Throws on transport/sidecar failure so the
 * volume route surfaces a 5xx (the user asked to change volume and it didn't).
 */
export async function setAirplayVolume(absolutePercent: number): Promise<number> {
  const res = await sidecarFetch('/volume', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ percent: absolutePercent }),
  })
  if (!res.ok) throw new Error(`airplay sidecar /volume returned ${res.status}`)
  const body = (await res.json()) as { volume_percent?: unknown }
  if (typeof body.volume_percent !== 'number') {
    throw new Error('airplay sidecar /volume: missing volume_percent')
  }
  return body.volume_percent
}

export type AirplaySessionAction = 'start' | 'stop'

/**
 * Drive the sidecar's AirPlay session lifecycle. `start` powers the Onkyo on,
 * remembers its current input, switches to AirPlay and begins streaming the
 * FIFO; `stop` restores the remembered input and powers it off. Both are
 * idempotent in the sidecar. Throws on transport/non-2xx so the caller (the
 * zone switch) can surface a living-room switch that didn't actually engage.
 */
export async function setAirplaySession(action: AirplaySessionAction): Promise<void> {
  const res = await sidecarFetch('/session', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ action }),
  }, SESSION_TIMEOUT_MS)
  if (!res.ok) throw new Error(`airplay sidecar /session ${action} returned ${res.status}`)
}
