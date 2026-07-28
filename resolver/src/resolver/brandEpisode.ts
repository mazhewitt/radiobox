/**
 * Resolve a brand PID to the playable episode vpid via the BBC Programmes
 * JSON API (last.json → children.json on the miss path → playlist.json).
 *
 * Brand pages are unreliable for the browser-based VPID extractor — measured
 * 2026-07-27: only 1 success in 10 attempts. This module uses the structured
 * Programmes endpoints instead, which return predictable JSON.
 *
 * `episodes/last.json` returns the last *broadcast*, which is the wrong
 * question for podcast-native and online-only brands: they were never
 * broadcast, so it answers `{"broadcasts":[]}` while the brand has perfectly
 * playable children. Measured over a 300-brand sample (2026-07-28), last.json
 * alone resolves 65.3% of brands and that shape is 82 of the 104 misses;
 * falling back to `children.json` recovers 91 of them, for a combined 95.7%.
 * (`episodes/player.json` 404s for these brands — it is not an alternative.)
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
// paid on every request in the chain in series and only then does the browser
// fallback start. The miss path is now up to THREE requests (last.json →
// children.json → playlist.json), so the default bounds the wasted time at
// 4.5 s on a reachable-but-hung Programmes API, on a play turn a listener is
// already waiting through. Measured from inside the resolver's bbc netns on the
// dev VM, each request completes in 240–459 ms, so 1.5 s per request still
// leaves 3–6× headroom over the real distribution.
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
  actual_start?: string | null
  first_broadcast_date?: string | null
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

interface ChildrenJson {
  children?: {
    programmes?: ProgrammeChild[]
  }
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

/**
 * GET a Programmes JSON endpoint under the shared timeout.
 *
 * Returns `null` on a non-200 or an unparseable body. A transport failure
 * (including the abort this schedules) throws, and the caller's outer catch
 * turns it into `null`.
 */
async function fetchProgrammesJson<T>(url: string): Promise<T | null> {
  const ctl = new AbortController()
  const timer = setTimeout(() => ctl.abort(), PROGRAMMES_TIMEOUT_MS)

  let resp: Response
  try {
    resp = await fetch(url, { signal: ctl.signal })
  }
  finally {
    clearTimeout(timer)
  }

  if (!resp.ok) return null

  try {
    return await resp.json() as T
  }
  catch {
    return null
  }
}

/**
 * Recency fields on a child, in priority order.
 *
 * A child resolves to ONE signal — the first of these that parses — rather
 * than to a blend, so that a child carrying several fields is not scored on
 * whichever happens to be furthest out. `available_until` leads because it is
 * the only one guaranteed to bear on playability; the two broadcast dates are
 * better than nothing when it is absent, which is the usual case.
 */
const RECENCY_FIELDS = ['available_until', 'actual_start', 'first_broadcast_date'] as const

/** The child's single recency timestamp, or `null` if it carries no parseable one. */
function recencySignal(child: ProgrammeChild): number | null {
  for (const field of RECENCY_FIELDS) {
    const raw = child[field]
    if (!raw) continue
    const parsed = new Date(raw).getTime()
    if (Number.isNaN(parsed)) continue // unparseable → try the next field
    return parsed
  }
  return null
}

/**
 * Choose the playable child most likely to be the newest episode.
 *
 * Document order carries NO recency information: `children.json` is ordered
 * reverse-alphabetically by title, measured across every brand checked — Pause
 * For Thought (3,516 children, page 1 running "Zena Kazeme…" → "Virginia
 * Luckett…"), Meridian (2,416), The Archive Hour (95). `b006qj9z` Today only
 * looks date-ordered because its episode titles ARE dates, which happen to sort
 * reverse-alphabetically.
 *
 * So recency has to come from the child's own fields, taken in the priority
 * order above; the greatest resolved signal wins. When no playable child yields
 * any parseable signal — the common case, since only 4 of the 91 recoverable
 * brands have a playable child with a parseable `available_until` — the choice
 * degrades to document-order-first, which is ARBITRARY. It returns *a* playable
 * episode, not the newest one.
 *
 * (The 91/104 recovery figure measures the value of consulting `children.json`
 * at all. It predates this pick rule, which is a correction made after it, and
 * is not evidence for the ordering logic here.)
 */
function pickNewestPlayableChild(programmes: ProgrammeChild[]): ProgrammeChild | null {
  const playable = programmes.filter(child =>
    child?.is_available_mediaset_pc_sd === true
    && isPlayable(child.available_until)
    && Boolean(child.pid))

  if (playable.length === 0) return null

  let best: ProgrammeChild | null = null
  let bestTime = Number.NEGATIVE_INFINITY

  for (const child of playable) {
    const signal = recencySignal(child)
    if (signal === null) continue
    if (signal > bestTime) {
      best = child
      bestTime = signal
    }
  }

  return best ?? playable[0]!
}

/**
 * Fallback for brands `episodes/last.json` cannot answer for: list the brand's
 * children and pick the newest playable one.
 *
 * Deliberately page 1 only, whatever the envelope's `total` says, and this
 * costs real accuracy: 20 of the 91 brands the fallback recovers have more than
 * one page (Pause For Thought 3,516 children / 71 pages; Meridian 2,416 / 49;
 * AFC Bournemouth 313 / 7). Since page 1 is an alphabetical slice rather than a
 * recent one, for those brands we pick the best of an arbitrary 50 — *a*
 * playable episode, not necessarily the newest. Accepted anyway: 71 requests on
 * a play turn a listener is waiting through is not an option, and the endpoint
 * offers no way to ask for a better page (`order=`, `sort=` and
 * `sortdirection=` are all ignored; `episodes/player.json` and
 * `episodes/next.json` 404 for these brands).
 */
async function resolveChildFromChildren(brandPid: string): Promise<ProgrammeChild | null> {
  const data = await fetchProgrammesJson<ChildrenJson>(
    `${PROGRAMMES_BASE}/programmes/${brandPid}/children.json`,
  )
  if (!data) return null

  const programmes = data.children?.programmes
  if (!Array.isArray(programmes)) return null

  return pickNewestPlayableChild(programmes)
}

/**
 * The child `episodes/last.json` points at, or `null` if that route cannot
 * produce a usable one — every such case is a cue to try `children.json`.
 *
 * Swallows transport failures rather than letting them propagate, because a
 * hung or dropped `last.json` is the likeliest real failure of the two and must
 * reach the fallback exactly like an empty `broadcasts` array does. Letting it
 * throw would send it straight to the outer catch and skip the fallback
 * entirely. The asymmetry is deliberate: a throw from `children.json` or
 * `playlist.json` still collapses to `null` via that outer catch, since at
 * those points there is nothing further to fall back to.
 */
async function resolveChildFromLastBroadcast(brandPid: string): Promise<ProgrammeChild | null> {
  let data: LastJson | null
  try {
    data = await fetchProgrammesJson<LastJson>(
      `${PROGRAMMES_BASE}/programmes/${brandPid}/episodes/last.json`,
    )
  }
  catch {
    return null
  }
  if (!data) return null

  const child = data.broadcasts?.[0]?.programme
  if (!child) return null

  // Playability gate
  if (child.is_available_mediaset_pc_sd !== true) return null
  if (!isPlayable(child.available_until)) return null
  if (!child.pid) return null

  return child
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
    // ── Step 1: the last broadcast, or the children list if there is none ──
    //
    // The fallback runs for EVERY way step 1 can fail to name a usable child,
    // transport failures included (see `resolveChildFromLastBroadcast`) —
    // but not for a failure after it, which is why the playlist fetch below is
    // outside this branch: once last.json has named a playable child, that
    // child is the right answer and a downstream 404 is not a reason to pick a
    // different one.

    const child = await resolveChildFromLastBroadcast(brandPid)
      ?? await resolveChildFromChildren(brandPid)

    if (!child) return null

    const episodePid = child.pid
    if (!episodePid) return null

    const title = buildTitle(child, brandPid)

    // ── Step 2: fetch playlist.json to find the playable vpid ─────────────

    const plData = await fetchProgrammesJson<PlaylistJson>(
      `${PROGRAMMES_BASE}/programmes/${episodePid}/playlist.json`,
    )
    if (!plData) return null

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
