/**
 * Resolve a brand PID to the playable episode vpid via the BBC Programmes
 * JSON API (last.json → playlist.json).
 *
 * Brand pages are unreliable for the browser-based VPID extractor — measured
 * 2026-07-27: only 1 success in 10 attempts. This module uses the structured
 * Programmes endpoints instead, which return predictable JSON.
 *
 * Resolution happens at play time (not catalog-build time) because episodes
 * carry `available_until` and churn daily; a build-time-captured child PID
 * goes stale within a day.
 */

const PROGRAMMES_BASE = (process.env.RADIOBOX_PROGRAMMES_BASE_URL ?? 'https://www.bbc.co.uk').replace(/\/$/, '')
// Override exists so a test or a slow-link deployment can shorten the request;
// an unset or unparseable value keeps the production default.
//
// 1.5 s, not the 3 s a JSON fetch might otherwise get, because this timeout is
// paid TWICE in series and only then does the browser fallback start — so the
// default bounds the wasted time at 3 s on a reachable-but-hung Programmes API,
// on a play turn a listener is already waiting through. Measured from inside
// the resolver's bbc netns on the dev VM, the pair completes in 240–459 ms, so
// 1.5 s per request still leaves 3–6× headroom over the real distribution.
const PROGRAMMES_TIMEOUT_MS = (() => {
  const override = Number.parseInt(process.env.RADIOBOX_PROGRAMMES_TIMEOUT_MS ?? '', 10)
  return Number.isNaN(override) ? 1_500 : override
})()

export interface BrandEpisode {
  vpid: string
  episodePid: string
  title: string
}

// ── Internal types (narrow shapes from the BBC Programmes API) ────────────────

interface ProgrammeChild {
  pid: string
  title: string
  is_available_mediaset_pc_sd?: boolean
  available_until?: string | null
  display_titles?: {
    title?: string
    subtitle?: string
  }
}

interface LastJson {
  broadcasts?: Array<{
    programme: ProgrammeChild
  }>
}

interface PlaylistJson {
  defaultAvailableVersion?: {
    pid: string
  } | null
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/** Build a human-readable title from the programme child. */
function buildTitle(child: ProgrammeChild, brandPid: string): string {
  const dt = child.display_titles
  if (dt) {
    const { title, subtitle } = dt
    if (title && subtitle) return `${title} — ${subtitle}`
    if (title) return title
  }
  if (child.title) return child.title
  return brandPid
}

/**
 * Check whether `available_until` permits playback.
 *
 * `null`, absent, or empty-string are all acceptable — they mean "no expiry
 * gate" rather than "expired". Only a parseable date in the past rejects.
 */
function isPlayable(until: string | null | undefined): boolean {
  if (!until) return true
  const parsed = new Date(until).getTime()
  if (Number.isNaN(parsed)) return true // unparseable → don't block
  return parsed > Date.now()
}

// ── Public API ────────────────────────────────────────────────────────────────

/**
 * Resolve a brand PID to the vpid of its currently playable episode.
 *
 * Returns `null` when the brand has no episodes, the episode is unavailable,
 * or any fetch/parse step fails. Never rejects.
 */
export async function resolveBrandEpisodeVpid(
  brandPid: string,
): Promise<BrandEpisode | null> {
  try {
    // ── Step 1: fetch last.json to find the latest episode ────────────────

    const lastUrl = `${PROGRAMMES_BASE}/programmes/${brandPid}/episodes/last.json`
    const lastCtl = new AbortController()
    const lastTimer = setTimeout(() => lastCtl.abort(), PROGRAMMES_TIMEOUT_MS)

    let lastResp: Response
    try {
      lastResp = await fetch(lastUrl, { signal: lastCtl.signal })
    }
    finally {
      clearTimeout(lastTimer)
    }

    if (!lastResp.ok) return null

    let lastData: LastJson
    try {
      lastData = await lastResp.json() as LastJson
    }
    catch {
      return null
    }

    const broadcast = lastData.broadcasts?.[0]
    if (!broadcast) return null

    const child = broadcast.programme
    if (!child) return null

    // Playability gate
    if (child.is_available_mediaset_pc_sd !== true) return null
    if (!isPlayable(child.available_until)) return null

    const episodePid = child.pid
    if (!episodePid) return null

    const title = buildTitle(child, brandPid)

    // ── Step 2: fetch playlist.json to find the playable vpid ─────────────

    const plUrl = `${PROGRAMMES_BASE}/programmes/${episodePid}/playlist.json`
    const plCtl = new AbortController()
    const plTimer = setTimeout(() => plCtl.abort(), PROGRAMMES_TIMEOUT_MS)

    let plResp: Response
    try {
      plResp = await fetch(plUrl, { signal: plCtl.signal })
    }
    finally {
      clearTimeout(plTimer)
    }

    if (!plResp.ok) return null

    let plData: PlaylistJson
    try {
      plData = await plResp.json() as PlaylistJson
    }
    catch {
      return null
    }

    const version = plData.defaultAvailableVersion
    if (!version) return null

    const vpid = version.pid
    if (!vpid) return null

    return { vpid, episodePid, title }
  }
  catch {
    return null
  }
}
