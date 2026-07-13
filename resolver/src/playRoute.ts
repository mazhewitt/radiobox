import type { FastifyInstance } from 'fastify'
import { withSpan } from './span.js'
import { startPlayback, stopPlayback, pausePlayback, unpausePlayback, getState, initAudioOut, initPlaybackDevice, ContentRef, duckPlayback, restorePlayback, seekPlayback, setHostVolume, setHostVolumeAbsolute } from './playback.js'
import type { Candidate } from './resolver/vpidExtraction.js'
import { ResolverError, ResolveKind, type Resolved } from './types.js'
import type { Resolver } from './resolver/index.js'
import { resolveStationId } from './catalog.js'
import { getVpnReadiness } from './vpn.js'
import { fetchSchedule } from './schedules.js'
import { getZoneInfo, setZone, isZone, getEffectiveZone, prepareZoneForPlayback, handleSpotifyPlayerEvent } from './zone.js'

async function ensureVpnReady(): Promise<void> {
  const vpn = await getVpnReadiness()
  if (!vpn.connected || vpn.detected_country !== 'GB') {
    throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
  }
}

interface PlayBody {
  kind: ResolveKind
  name: string
}

function resolvedToContentRef(resolved: Resolved, kind: ResolveKind, name: string): ContentRef {
  return {
    url: resolved.stream_url,
    title: resolved.title,
    source: resolved.tier,
    tier: resolved.tier,
    cookieRequired: false,
    stationId: kind === 'live_radio' ? resolveStationId(name) ?? undefined : undefined,
  }
}

function candidateResolvedToContentRef(resolved: Resolved): ContentRef {
  return {
    url: resolved.stream_url,
    title: resolved.title,
    source: resolved.tier,
    tier: resolved.tier,
    cookieRequired: false,
  }
}

/**
 * Register the playback routes: POST /play, POST /pause, POST /stop, GET /state
 */
export function registerPlayRoute(app: FastifyInstance, deps: { resolver: Resolver }): void {
  const { resolver } = deps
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

    try {
      const query = body.kind === 'live_radio'
        ? { kind: 'live_radio' as const, name: body.name }
        : { kind: 'audio_search' as const, name: body.name }
      const resolved = await resolver.resolveContent(query)
      const contentRef = resolvedToContentRef(resolved, body.kind, body.name)
      // Prepare the active zone BEFORE spawning mpv: bring up the living-room
      // AirPlay session (so the FIFO reader is attached before the first sample)
      // and pick the target sink. startPlayback then launches mpv directly on it.
      await prepareZoneForPlayback()
      await startPlayback(contentRef)

      const playingState = await waitForPlayingOrError(FIRST_PLAYING_TIMEOUT_MS)

      return reply.status(200).send({
        state: playingState.state,
        title: playingState.title ?? contentRef.title,
        source: contentRef.source,
        started_at: playingState.startedAt,
      })
    } catch (err) {
      const mapped = mapPlaybackError(err)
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
          // Canonical score carried on the candidate payload; the orchestrator
          // echoes the whole candidate back, so accept (and ignore) it here.
          score: { type: 'number' },
        },
      },
    },
  }, async (req, reply) => {
    const candidate = req.body as Candidate
    try {
      const resolved = await resolver.resolveContent({ kind: 'audio_candidate', candidate })
      const contentRef = candidateResolvedToContentRef(resolved)
      await prepareZoneForPlayback()
      await startPlayback(contentRef)
      const playingState = await waitForPlayingOrError(FIRST_PLAYING_TIMEOUT_MS)
      return reply.status(200).send({
        state: playingState.state,
        title: playingState.title ?? contentRef.title,
        source: contentRef.source,
        started_at: playingState.startedAt,
      })
    } catch (err) {
      const mapped = mapPlaybackError(err)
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

  // POST /volume/host — adjust the host ALSA Master volume.
  // This is separate from the mpv per-instance volume knob (duck/restore).
  // Accepts exactly one of:
  //   { delta_percent: integer }    signed delta in [-100, 100]
  //   { absolute_percent: integer } absolute target in [0, 100]
  // Returns: { volume_percent: integer, clamped: boolean }
  app.post('/volume/host', {
    schema: {
      body: {
        type: 'object',
        properties: {
          delta_percent: { type: 'integer', minimum: -100, maximum: 100 },
          absolute_percent: { type: 'integer', minimum: 0, maximum: 100 },
        },
        additionalProperties: false,
      },
    },
  }, async (req, reply) => {
    const body = req.body as { delta_percent?: number; absolute_percent?: number }
    const hasDelta = body.delta_percent !== undefined
    const hasAbsolute = body.absolute_percent !== undefined
    if ((hasDelta && hasAbsolute) || (!hasDelta && !hasAbsolute)) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'exactly one of delta_percent or absolute_percent required' } })
    }
    try {
      const result = hasDelta
        ? await setHostVolume(body.delta_percent!)
        : await setHostVolumeAbsolute(body.absolute_percent!)
      return reply.status(200).send({
        volume_percent: result.volumePercent,
        clamped: result.clamped,
      })
    } catch (err) {
      // Diagnostic accuracy: the living_room path calls the pyatv sidecar, not amixer.
      const kind = getEffectiveZone() === 'living_room' ? 'airplay_sidecar_failed' : 'amixer_failed'
      return reply.status(500).send({ error: { kind, message: String(err) } })
    }
  })

  // GET /output/zone — current active content zone (speaker-zones).
  // Returns the effective zone, the persisted preference, and whether a sink
  // is currently live (active:false when PipeWire is unavailable).
  app.get('/output/zone', async (_req, reply) => {
    return reply.status(200).send(getZoneInfo())
  })

  // POST /output/zone { zone } — switch the active content zone. Re-routes
  // in-flight content (no player restart), persists the choice, returns the
  // new zone. Unknown zone → 400. Unreachable living-room receiver → 503 with
  // a zone_unreachable envelope the voice skill speaks.
  app.post<{ Body: { zone?: unknown } }>('/output/zone', async (req, reply) => {
    const zone = req.body?.zone
    if (!isZone(zone)) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'zone must be "kitchen" or "living_room"' } })
    }
    try {
      const result = await setZone(zone)
      if (result.ok) {
        return reply.status(200).send({ ok: true, zone: result.zone })
      }
      const kind = result.reason === 'unreachable' ? 'zone_unreachable' : 'pipewire_unavailable'
      const message = result.reason === 'unreachable'
        ? 'cannot reach the living room speaker'
        : 'audio engine unavailable'
      return reply.status(503).send({ ok: false, zone: result.zone, error: { kind, message } })
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /spotify/event { event } — librespot's --onevent hook (task 4.13).
  // The hook fires on EVERY player event; only the content-lifecycle ones
  // matter here ('playing' brings the living-room session up + routes the
  // stream, 'paused'/'stopped' tear it down unless mpv still owns it). Other
  // events are acknowledged with 204 so librespot never logs hook failures.
  app.post<{ Body: { event?: unknown } }>('/spotify/event', async (req, reply) => {
    const event = req.body?.event
    if (typeof event !== 'string') {
      return reply.status(400).send({ error: { kind: 'validation', message: 'event must be a string' } })
    }
    if (event !== 'playing' && event !== 'paused' && event !== 'stopped') {
      return reply.status(204).send()
    }
    await handleSpotifyPlayerEvent(event)
    return reply.status(200).send({ ok: true })
  })

  // POST /seek — seek playback position.
  // Absolute mode: { position_s: number } → mpv IPC `seek <n> absolute`
  // Relative mode: { position_s: number, mode: "relative_back_from_live" } →
  //   if mpv is on master live URL: kill+restart on shim URL, seek to live edge - n
  //   if mpv is already on shim URL: pure mpv IPC `seek -<n> relative`
  // Live-edge mode: { mode: "live_edge" } →
  //   if mpv is on shim URL: kill+restart on master live URL (swapped: true)
  //   if mpv is already on master: no-op (swapped: false)
  // Returns HTTP 409 when no playback is active, or no_active_live_playback for live_edge.
  // Returns HTTP 200 with ok:false when seek exceeds the live buffer (seek_out_of_buffer).
  app.post('/seek', {
    schema: {
      body: {
        type: 'object',
        properties: {
          position_s: { type: 'integer', minimum: 0, maximum: 100000 },
          delta_s: { type: 'integer', minimum: -100000, maximum: 100000 },
          mode: { type: 'string', enum: ['relative_back_from_live', 'live_edge', 'relative_on_demand', 'relative_within_buffer'] },
        },
      },
    },
  }, async (req, reply) => {
    const { position_s, delta_s, mode } = req.body as { position_s?: number; delta_s?: number; mode?: string }
    const seekMode: import('./playback.js').SeekMode = mode === 'relative_back_from_live'
      ? 'relative_back_from_live'
      : mode === 'live_edge'
        ? 'live_edge'
        : mode === 'relative_on_demand'
          ? 'relative_on_demand'
          : mode === 'relative_within_buffer'
            ? 'relative_within_buffer'
            : 'absolute'
    // position_s is required for absolute and relative_back_from_live; omittable for live_edge.
    // delta_s is required for relative_on_demand and relative_within_buffer.
    if ((seekMode === 'relative_on_demand' || seekMode === 'relative_within_buffer')) {
      if (typeof delta_s !== 'number') {
        return reply.status(400).send({ error: { kind: 'validation', message: 'delta_s required' } })
      }
    } else if (seekMode !== 'live_edge' && typeof position_s !== 'number') {
      return reply.status(400).send({ error: { kind: 'validation', message: 'position_s required' } })
    }
    try {
      const result = await seekPlayback(position_s, seekMode, delta_s)
      if (!result.ok && (result.error?.kind === 'no_active_playback' || result.error?.kind === 'no_active_live_playback' || result.error?.kind === 'wrong_kind')) {
        return reply.status(409).send({ ok: false, error: result.error })
      }
      const wire: Record<string, unknown> = { ok: result.ok }
      if (result.positionS !== undefined) wire.position_s = result.positionS
      if (result.rewoundS !== undefined) wire.rewound_s = result.rewoundS
      if (result.swapped !== undefined) wire.swapped = result.swapped
      if (result.clamped !== undefined) wire.clamped = result.clamped
      if (result.status !== undefined) wire.status = result.status
      if (seekMode === 'live_edge') wire.mode = 'live_edge'
      if (result.error) {
        const err: Record<string, unknown> = { kind: result.error.kind }
        if (result.error.bufferedS !== undefined) err.buffered_s = result.error.bufferedS
        if (result.error.message !== undefined) err.message = result.error.message
        if (result.error.expected !== undefined) err.expected = result.error.expected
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
        await ensureVpnReady()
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

function mapPlaybackError(err: unknown): { status: number; payload: any } {
  if (err instanceof ResolverError) {
    const payload = {
      error: {
        kind: err.kind,
        message: err.message,
        ...(err.kind === 'tier_exhausted' ? { tried: err.tried ?? [] } : {}),
      },
    }
    return { status: err.status, payload }
  }
  return { status: 502, payload: { error: { kind: 'upstream_bad', message: err instanceof Error ? err.message : String(err) } } }
}
