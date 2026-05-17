import type { FastifyInstance } from 'fastify'
import { withSpan } from './span.js'
import { startPlayback, stopPlayback, pausePlayback, unpausePlayback, getState, initAudioOut, initPlaybackDevice, ContentRef, duckPlayback, restorePlayback, seekPlayback, setHostVolume } from './playback.js'
import { resolveLiveRadio as resolveLiveRadioTier2, resolveOnDemand as resolveOnDemandTier2 } from './tiers/tier2MediaSelector.js'
import { resolvePodcast as resolveTier1Rss } from './tiers/tier1Rss.js'
import { mergedAudioSearch } from './mergedSearch.js'
import { Candidate, resolveOnDemand as resolveOnDemandCandidate, ResolveNotFoundError } from './resolver.js'
import { scoreTitle } from './resolveRoute.js'
import { ResolverError, ResolveKind, TriedTier } from './types.js'
import { getVpnReadiness } from './vpn.js'
import { getCookieHeader } from './cookieJar.js'
import { getPage } from './browser.js'
import { resolveStationId } from './catalog.js'
import { handleLoginRedirect } from './auth.js'
import { ensureVpnReady } from './resolveRoute.js'
import { fetchSchedule } from './schedules.js'

function pickBestCandidate(query: string, candidates: Candidate[]): Candidate | null {
  if (candidates.length === 0) return null
  let best = candidates[0]
  let bestScore = -1
  for (const c of candidates) {
    const s = scoreTitle(query, c.title)
    if (s > bestScore) {
      bestScore = s
      best = c
    }
  }
  return best
}

interface PlayBody {
  kind: ResolveKind
  name: string
}

/**
 * Register the playback routes: POST /play, POST /pause, POST /stop, GET /state
 */
export function registerPlayRoute(app: FastifyInstance): void {
  // Initialize audio output on startup
  const audioOut = process.env.RADIOBOX_AUDIO_OUT ?? 'null'
  initAudioOut(audioOut)
  initPlaybackDevice(process.env.RADIOBOX_PLAYBACK_DEVICE)

  // Install response-validation hook: strip stream_url from playback responses
  app.addHook('onSend', async (_req, reply, payload) => {
    const path = reply.request.url
    if (path.includes('/play') || path.includes('/pause') || path.includes('/stop') || path.includes('/state')) {
      if (typeof payload === 'string') {
        try {
          const obj = JSON.parse(payload)
          stripStreamUrl(obj)
          return JSON.stringify(obj)
        } catch {
          // Not JSON, pass through
        }
      }
    }
    return payload
  })

  // POST /play
  app.post('/play', {
    schema: {
      body: {
        type: 'object',
        required: ['kind', 'name'],
        additionalProperties: false,
        properties: {
          kind: { type: 'string', enum: ['live_radio', 'audio'] },
          name: { type: 'string', minLength: 1 },
        },
      },
    },
  }, async (req, reply) => {
    const body = req.body as PlayBody
    if (!body?.kind || typeof body?.name !== 'string' || !body.name.trim()) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'Request body must include kind and name' } })
    }

    const tried: TriedTier[] = []

    try {
      const contentRef = await resolveToContentRef(body.kind, body.name, tried)
      const state = await startPlayback(contentRef)

      // Wait for mpv to actually start advancing playback-time. 10 s budget
      // covers cold-start HLS handshake + first-segment fetch with the
      // ffmpeg reconnect flag set; tighter (e.g. 5 s) was tripping a false
      // `no_playback_time_advance` even when playback subsequently started fine.
      const playingState = await waitForPlayingOrError(FIRST_PLAYING_TIMEOUT_MS)

      return reply.status(200).send({
        state: playingState.state,
        title: playingState.title ?? contentRef.title,
        source: contentRef.source,
        started_at: playingState.startedAt,
      })
    } catch (err) {
      const mapped = mapPlaybackError(reply, err, tried)
      return reply.status(mapped.status).send(mapped.payload)
    }
  })

  // POST /play/chosen — orchestrator-driven ranked flow: pre-selected candidate → resolve + play
  app.post('/play/chosen', {
    schema: {
      body: {
        type: 'object',
        required: ['programme_id', 'title', 'href'],
        additionalProperties: false,
        properties: {
          programme_id: { type: 'string', minLength: 1 },
          title: { type: 'string', minLength: 1 },
          href: { type: 'string', minLength: 1 },
          source: { type: 'string', enum: ['tier1', 'tier3'] },
        },
      },
    },
  }, async (req, reply) => {
    const candidate = req.body as Candidate
    const tried: TriedTier[] = []
    try {
      const contentRef = await resolveChosenToContentRef(candidate, tried)
      await startPlayback(contentRef)
      const playingState = await waitForPlayingOrError(FIRST_PLAYING_TIMEOUT_MS)
      return reply.status(200).send({
        state: playingState.state,
        title: playingState.title ?? contentRef.title,
        source: contentRef.source,
        started_at: playingState.startedAt,
      })
    } catch (err) {
      const mapped = mapPlaybackError(reply, err, tried)
      return reply.status(mapped.status).send(mapped.payload)
    }
  })

  // POST /pause
  app.post('/pause', async (_req, reply) => {
    try {
      const state = await pausePlayback()
      return reply.status(200).send({ state: state.state, title: state.title, started_at: state.startedAt })
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /unpause
  app.post('/unpause', async (_req, reply) => {
    try {
      const state = await unpausePlayback()
      return reply.status(200).send({ state: state.state, title: state.title, started_at: state.startedAt })
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /stop
  app.post('/stop', async (_req, reply) => {
    try {
      const state = await stopPlayback()
      return reply.status(200).send({ state: state.state, title: state.title, started_at: state.startedAt })
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // GET /state
  app.get('/state', async (_req, reply) => {
    try {
      const state = getState()
      return reply.status(200).send(state)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /volume/duck — voice-timers §4.4. Attenuate by `delta_db` while
  // a chime plays. MUST NOT pause mpv (Decision 3): live HLS keeps
  // rotating so the listener returns to the same point in the broadcast.
  app.post<{ Body: { delta_db?: number } }>('/volume/duck', async (req, reply) => {
    try {
      const deltaDb = typeof req.body?.delta_db === 'number' ? req.body.delta_db : 20
      const result = await duckPlayback(deltaDb)
      // voice-timers debug: log the actual response so we can correlate
      // with restore behaviour during a chime fire.
      app.log.info({ msg: 'volume/duck result', result })
      return reply.status(200).send(result)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /volume/restore — voice-timers §4.4. Undo a prior duck.
  app.post('/volume/restore', async (_req, reply) => {
    try {
      const result = await restorePlayback()
      app.log.info({ msg: 'volume/restore result', result })
      return reply.status(200).send(result)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /volume/host — adjust the host ALSA Master volume by a signed delta.
  // This is separate from the mpv per-instance volume knob (duck/restore).
  // Schema: { delta_percent: integer } in [-100, 100].
  // Returns: { volume_percent: integer, clamped: boolean }
  app.post('/volume/host', {
    schema: {
      body: {
        type: 'object',
        required: ['delta_percent'],
        properties: {
          delta_percent: { type: 'integer', minimum: -100, maximum: 100 },
        },
      },
    },
  }, async (req, reply) => {
    const { delta_percent } = req.body as { delta_percent: number }
    try {
      const result = await setHostVolume(delta_percent)
      return reply.status(200).send({
        volume_percent: result.volumePercent,
        clamped: result.clamped,
      })
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'amixer_failed', message: String(err) } })
    }
  })

  // POST /seek — seek playback position.
  // Absolute mode: { position_s: number } → mpv IPC `seek <n> absolute`
  // Relative mode: { position_s: number, mode: "relative_back_from_live" } → mpv IPC `seek -<n> relative`
  // Returns HTTP 409 when no playback is active.
  // Returns HTTP 200 with ok:false when seek exceeds the live buffer (seek_out_of_buffer).
  app.post('/seek', {
    schema: {
      body: {
        type: 'object',
        required: ['position_s'],
        properties: {
          position_s: { type: 'integer', minimum: 0, maximum: 100000 },
          mode: { type: 'string', enum: ['relative_back_from_live'] },
        },
      },
    },
  }, async (req, reply) => {
    const { position_s, mode } = req.body as { position_s: number; mode?: string }
    const seekMode = mode === 'relative_back_from_live' ? 'relative_back_from_live' : 'absolute'
    try {
      const result = await seekPlayback(position_s, seekMode)
      if (!result.ok && result.error?.kind === 'no_active_playback') {
        return reply.status(409).send({ ok: false, error: result.error })
      }
      const wire: Record<string, unknown> = { ok: result.ok }
      if (result.positionS !== undefined) wire.position_s = result.positionS
      if (result.rewoundS !== undefined) wire.rewound_s = result.rewoundS
      if (result.error) {
        const err: Record<string, unknown> = { kind: result.error.kind }
        if (result.error.bufferedS !== undefined) err.buffered_s = result.error.bufferedS
        wire.error = err
      }
      return reply.status(200).send(wire)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // GET /schedules/:station_pid/:date — proxy to BBC's schedule JSON, used
  // by the orchestrator's restart-on-live-radio path to find the currently
  // airing programme's start time. UK-gated.
  app.get<{ Params: { station_pid: string; date: string } }>(
    '/schedules/:station_pid/:date',
    async (req, reply) => {
      const { station_pid, date } = req.params
      if (!/^[a-z0-9_]+$/.test(station_pid)) {
        return reply.status(400).send({ error: { kind: 'validation', message: 'invalid station_pid' } })
      }
      if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) {
        return reply.status(400).send({ error: { kind: 'validation', message: 'date must be YYYY-MM-DD' } })
      }
      try {
        await ensureVpnReady('live_radio')
        const schedule = await fetchSchedule(station_pid, date)
        return reply.status(200).send({
          programmes: schedule.programmes.map(p => ({
            pid: p.pid,
            title: p.title,
            start_time: p.startTime,
            end_time: p.endTime,
          })),
        })
      } catch (err) {
        if (err instanceof ResolverError) {
          return reply.status(err.status).send({ error: { kind: err.kind, message: err.message } })
        }
        return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
      }
    },
  )
}

/**
 * Walk an object and remove any `stream_url` fields (defence-in-depth).
 */
function stripStreamUrl(obj: unknown): void {
  if (obj === null || typeof obj !== 'object') return
  if (Array.isArray(obj)) {
    for (const item of obj) stripStreamUrl(item)
    return
  }
  const record = obj as Record<string, unknown>
  delete record.stream_url
  for (const value of Object.values(record)) {
    stripStreamUrl(value)
  }
}

/**
 * Resolve a {kind, name} into a ContentRef that playback.ts can consume.
 */
async function resolveToContentRef(kind: ResolveKind, name: string, tried: TriedTier[]): Promise<ContentRef> {
  switch (kind) {
    case 'live_radio': return await resolveLiveRadio(name, tried)
    case 'audio': return await resolveOnDemand(name, tried)
  }
}

async function resolveLiveRadio(name: string, tried: TriedTier[]): Promise<ContentRef> {
  const stationId = resolveStationId(name)
  if (!stationId) {
    throw new ResolverError('unknown_entity', 404, `Unknown station '${name}'`)
  }

  await withSpan('resolver.tier1', { outcome: 'skip', skip_reason: 'live_radio' }, async () => {})

  const tier2Attrs: Record<string, unknown> = { outcome: 'miss' }
  let result: ContentRef | undefined

  const vpn = await getVpnReadiness()
  if (vpn.connected && vpn.detected_country === 'GB') {
    try {
      result = await withSpan('resolver.tier2', tier2Attrs, async () => {
        const cookieHeader = await getCookieHeader('https://www.bbc.co.uk')
        const resolved = await resolveLiveRadioTier2(stationId, name, cookieHeader)
        tier2Attrs.outcome = 'win'
        return {
          url: resolved.stream_url,
          title: resolved.title,
          source: resolved.tier,
          tier: resolved.tier,
          cookieRequired: false,
          stationId,
        }
      })
    } catch (error) {
      const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
      tried.push({ tier: 'tier2', reason: mapped.message })
    }
  } else {
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'vpn_unavailable' }, async () => {})
  }

  await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'live_radio_no_tier3' }, async () => {})

  if (result) return result
  throw new ResolverError('tier_exhausted', 422, `All live-radio tiers failed for '${name}' — tier3 via browser requires MediaSelector and is not directly available from playRoute`, tried)
}

async function resolveOnDemand(name: string, tried: TriedTier[]): Promise<ContentRef> {
  await ensureVpnReady('audio')

  const page = await getPage()
  const result = await mergedAudioSearch(page, name)
  const chosen = pickBestCandidate(name, result.candidates)
  if (!chosen) throw new ResolveNotFoundError(`No matching programme found for query: ${name}`)

  return await resolveChosenToContentRef(chosen, tried)
}

/**
 * Resolve a pre-selected candidate to a playable ContentRef, branching on the
 * carried `source` annotation:
 *   - tier1: RSS path (most recent enclosure URL, no MediaSelector, no VPN/browser)
 *   - tier3 (default): VPID extraction + MediaSelector
 *
 * Per design Decision 3 there is no second-chance Tier 1 lookup after a Tier 3
 * candidate fails MediaSelector — the merge step has already had its chance to
 * surface a Tier 1 candidate for any brand with a public RSS feed.
 *
 * Always emits resolver.tier1, resolver.tier2, and resolver.tier3 spans
 * (skipped tiers carry outcome: 'skip').
 */
async function resolveChosenToContentRef(candidate: Candidate, tried: TriedTier[]): Promise<ContentRef> {
  if (candidate.source === 'tier1') {
    const tier1Attrs: Record<string, unknown> = { outcome: 'miss' }
    let result: ContentRef | undefined
    try {
      result = await withSpan('resolver.tier1', tier1Attrs, async () => {
        const resolved = await resolveTier1Rss(candidate.programme_id, candidate.title)
        tier1Attrs.outcome = 'win'
        return {
          url: resolved.stream_url,
          title: resolved.title,
          source: 'tier1' as const,
          tier: 'tier1' as const,
          cookieRequired: false,
        }
      })
    } catch (error) {
      const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
      tried.push({ tier: 'tier1', reason: mapped.message })
      await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
      await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
      throw new ResolverError('tier_exhausted', 422, `Tier 1 RSS resolution failed for '${candidate.title}'`, tried)
    }
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
    await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
    return result!
  }

  // tier3 candidate: browser resolution + MediaSelector (tier2)
  await withSpan('resolver.tier1', { outcome: 'skip', skip_reason: 'tier3_candidate' }, async () => {})
  await ensureVpnReady('audio')
  const page = await getPage()

  const tier3Attrs: Record<string, unknown> = { outcome: 'miss' }
  let metadata: { vpid: string; title: string }
  try {
    metadata = await withSpan('resolver.tier3', tier3Attrs, async () => {
      const m = await resolveOnDemandCandidate(page, candidate)
      tier3Attrs.outcome = 'win'
      return m
    })
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier3_browser_failed' }, async () => {})
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }

  const tier2Attrs: Record<string, unknown> = { outcome: 'miss' }
  try {
    return await withSpan('resolver.tier2', tier2Attrs, async () => {
      const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title)
      tier2Attrs.outcome = 'win'
      return {
        url: resolved.stream_url,
        title: resolved.title,
        source: 'tier3' as const,
        tier: 'tier3' as const,
        // pc/cvid signed URLs are anonymous — no cookies needed for mpv
        cookieRequired: false,
      }
    })
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }
}

/**
 * Wait for mpv to actually advance `playback-time`, not just go non-idle.
 *
 * The gate succeeds when we observe two cached `mediaTime` samples that are
 * ≥ 0.5s apart within `timeoutMs` of wall clock; sampled at 100 ms.
 * On timeout we emit `attrs.reason: "no_playback_time_advance"` and treat it
 * as an `error` state for the caller. State-side terminals (`error`, `idle`)
 * short-circuit immediately as they did before.
 */
export const FIRST_PLAYING_POLL_MS = 100
export const FIRST_PLAYING_MIN_DELTA = 0.5
export const FIRST_PLAYING_TIMEOUT_MS = 10_000

export interface FirstPlayingSnapshotInput {
  state: string
  mediaTime?: number | null
  title?: string
  startedAt?: string
}

export type FirstPlayingDecision =
  | { kind: 'terminal'; state: string; title?: string; startedAt?: string }
  | { kind: 'pending' }
  | { kind: 'satisfied'; title?: string; startedAt?: string }

/**
 * Pure decision step for one polling tick of the first-playing gate. Tracks
 * the first observed mediaTime via `tracker.firstSample`; returns 'satisfied'
 * once a later sample is ≥ FIRST_PLAYING_MIN_DELTA past the first.
 */
export function evaluateFirstPlayingSnapshot(
  snapshot: FirstPlayingSnapshotInput,
  tracker: { firstSample: number | null },
): FirstPlayingDecision {
  if (snapshot.state === 'error' || snapshot.state === 'idle') {
    return { kind: 'terminal', state: snapshot.state, title: snapshot.title, startedAt: snapshot.startedAt }
  }
  const mediaTime = typeof snapshot.mediaTime === 'number' ? snapshot.mediaTime : null
  if (mediaTime !== null) {
    if (tracker.firstSample === null) {
      tracker.firstSample = mediaTime
    } else if (mediaTime - tracker.firstSample >= FIRST_PLAYING_MIN_DELTA) {
      return { kind: 'satisfied', title: snapshot.title, startedAt: snapshot.startedAt }
    }
  }
  return { kind: 'pending' }
}

async function waitForPlayingOrError(timeoutMs: number): Promise<{ state: string; title?: string; startedAt?: string }> {
  const spanAttrs: Record<string, unknown> = { timeout_ms: timeoutMs, poll_count: 0 }
  return withSpan('resolver.mpv.first_playing', spanAttrs, async () => {
    let pollCount = 0
    const tracker = { firstSample: null as number | null }
    const start = Date.now()
    while (Date.now() - start < timeoutMs) {
      const state = getState()
      const decision = evaluateFirstPlayingSnapshot(state, tracker)
      if (decision.kind === 'terminal') {
        spanAttrs.poll_count = pollCount
        return { state: decision.state, title: decision.title, startedAt: decision.startedAt }
      }
      if (decision.kind === 'satisfied') {
        spanAttrs.poll_count = pollCount
        return { state: 'playing', title: decision.title, startedAt: decision.startedAt }
      }

      await new Promise(r => setTimeout(r, FIRST_PLAYING_POLL_MS))
      pollCount++
    }
    spanAttrs.poll_count = pollCount
    spanAttrs.reason = 'no_playback_time_advance'
    const s = getState()
    // Timed out without observing real playback-time advance. Treat as error so
    // /play surfaces this rather than reporting a misleading 200 OK.
    return { state: 'error', title: s.title, startedAt: s.startedAt }
  })
}

function mapPlaybackError(reply: any, err: unknown, tried: TriedTier[]): { status: number; payload: any } {
  if (err instanceof ResolverError) {
    const payload = {
      error: {
        kind: err.kind,
        message: err.message,
        ...(err.kind === 'tier_exhausted' ? { tried } : {}),
      },
    }
    return { status: err.status, payload }
  }
  if (err instanceof ResolveNotFoundError) {
    return { status: 404, payload: { error: { kind: 'unknown_entity', message: err.message } } }
  }
  return { status: 502, payload: { error: { kind: 'upstream_bad', message: err instanceof Error ? err.message : String(err) } } }
}
