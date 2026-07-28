import type { FastifyInstance } from 'fastify'
import { startPlayback, stopPlayback, pausePlayback, unpausePlayback, getState, initAudioOut, initPlaybackDevice, ContentRef } from './playback.js'
import type { Candidate } from './resolver/vpidExtraction.js'
import { ResolverError, ResolveKind, type Resolved } from './types.js'
import type { Resolver } from './resolver/index.js'
import { resolveStationId } from './catalog.js'
import { getVpnReadiness } from './vpn.js'
import { fetchSchedule } from './schedules.js'
import { prepareZoneForPlayback } from './zone.js'
import { FIRST_PLAYING_TIMEOUT_MS, waitForPlayingOrError } from './firstPlaying.js'
import { registerVolumeRoutes } from './volumeRoutes.js'
import { registerZoneRoutes } from './zoneRoutes.js'
import { registerSeekRoute } from './seekRoute.js'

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
          // Same reason as `score`, and load-bearing for deploy ordering: both
          // these bodies are `additionalProperties: false`, and the orchestrator
          // posts the WHOLE candidate. An unlisted new field is a 400 on every
          // ranked on-demand turn during a mixed deploy. Accepted and ignored —
          // `phonetic` is an orchestrator-side decision input only.
          phonetic: { type: 'boolean' },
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

  registerVolumeRoutes(app)
  registerZoneRoutes(app)
  registerSeekRoute(app)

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
