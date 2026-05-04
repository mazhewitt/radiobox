import type { FastifyInstance } from 'fastify'
import { startPlayback, stopPlayback, pausePlayback, unpausePlayback, getState, initAudioOut, ContentRef } from './playback.js'
import { resolveLiveRadio as resolveLiveRadioTier2, resolveOnDemand as resolveOnDemandTier2 } from './tiers/tier2MediaSelector.js'
import { resolvePodcast as resolvePodcastRss } from './tiers/tier1Rss.js'
import { ResolveNotFoundError } from './resolver.js'
import { ResolverError, ResolveKind, TriedTier } from './types.js'
import { getVpnReadiness } from './vpn.js'
import { getCookieHeader } from './cookieJar.js'
import { getPage } from './browser.js'
import { resolveOnDemand as resolveMetadata } from './resolver.js'
import { resolvePodcastId, resolveStationId } from './catalog.js'
import { handleLoginRedirect } from './auth.js'
import { ensureVpnReady } from './resolveRoute.js'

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
          kind: { type: 'string', enum: ['live_radio', 'podcast', 'on_demand'] },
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

      // Wait briefly for mpv to move from loading to playing
      const playingState = await waitForPlayingOrError(5000)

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
    case 'podcast': return await resolvePodcast(name, tried)
    case 'on_demand': return await resolveOnDemand(name, tried)
  }
}

async function resolveLiveRadio(name: string, tried: TriedTier[]): Promise<ContentRef> {
  const stationId = resolveStationId(name)
  if (!stationId) {
    throw new ResolverError('unknown_entity', 404, `Unknown station '${name}'`)
  }

  // Try tier2 first
  const vpn = await getVpnReadiness()
  if (vpn.connected && vpn.detected_country === 'GB') {
    try {
      // Fetch BBC cookies before resolving — MediaSelector returns a
      // supplier-rotated URL and a warm browser session keeps its response
      // shape consistent with the web player.
      const cookieHeader = await getCookieHeader('https://www.bbc.co.uk')
      const resolved = await resolveLiveRadioTier2(stationId, name, cookieHeader)
      return {
        url: resolved.stream_url,
        title: resolved.title,
        source: resolved.tier,
        tier: resolved.tier,
        // Live radio resolves to the unauthenticated nonuk Cloudfront
        // manifest. Attaching the BBC cookie jar there is wasteful —
        // Cloudfront ignores it — and is actively harmful: the full
        // cookie header is large enough to trip ffmpeg's "overlong
        // headers" guard, which then refuses to fetch the manifest and
        // mpv exits with code 2 before any audio reaches ALSA.
        cookieRequired: false,
      }
    } catch (error) {
      const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
      tried.push({ tier: 'tier2', reason: mapped.message })
    }
  }

  // Fall back to tier3 (browser)
  throw new ResolverError('tier_exhausted', 422, `All live-radio tiers failed for '${name}' — tier3 via browser requires MediaSelector and is not directly available from playRoute`, tried)
}

async function resolvePodcast(name: string, tried: TriedTier[]): Promise<ContentRef> {
  const programmeId = resolvePodcastId(name)
  if (!programmeId) {
    throw new ResolverError('unknown_entity', 404, `Unknown podcast '${name}'`)
  }

  // Try tier1 first
  try {
    const resolved = await resolvePodcastRss(programmeId, name)
    return {
      url: resolved.stream_url,
      title: resolved.title,
      source: resolved.tier,
      tier: resolved.tier,
      // Tier 1 RSS podcast URLs resolve to open.live.bbc.co.uk which
      // isBbcRelatedUrl matches, so the default cookie-attachment path
      // would hand mpv the full BBC cookie jar. That jar is large enough
      // to trip ffmpeg's "overlong headers" guard (same issue as the
      // unauthenticated Cloudfront live-radio URLs). The RSS MP3s don't
      // need authentication — cookieRequired: false suppresses the header.
      cookieRequired: false,
    }
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier1', reason: mapped.message })
  }

  // Fall back to tier3 (browser)
  const page = await getPage()
  const metadata = await resolveMetadata(page, name)
  const cookieHeader = await getCookieHeader()
  const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title, cookieHeader)
  return {
    url: resolved.stream_url,
    title: resolved.title,
    source: 'tier3',
    tier: 'tier3',
    cookieRequired: true,
  }
}

async function resolveOnDemand(name: string, tried: TriedTier[]): Promise<ContentRef> {
  await ensureVpnReady('on_demand')

  const page = await getPage()
  const metadata = await resolveMetadata(page, name)
  const cookieHeader = await getCookieHeader()

  try {
    const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title, cookieHeader)
    return {
      url: resolved.stream_url,
      title: resolved.title,
      source: 'tier3',
      tier: 'tier3',
      cookieRequired: true,
    }
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    if (mapped.kind === 'upstream_bad' && mapped.message.includes('selectionunavailable')) {
      await handleLoginRedirect(page, metadata.url)
      const refreshedCookies = await getCookieHeader()
      const retried = await resolveOnDemandTier2(metadata.vpid, metadata.title, refreshedCookies)
      return {
        url: retried.stream_url,
        title: retried.title,
        source: 'tier3',
        tier: 'tier3',
        cookieRequired: true,
      }
    }

    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `All on-demand tiers failed for '${name}'`, tried)
  }
}

/**
 * Wait for the playback state to be 'playing' or 'error', or timeout.
 */
async function waitForPlayingOrError(timeoutMs: number): Promise<{ state: string; title?: string; startedAt?: string }> {
  const start = Date.now()
  while (Date.now() - start < timeoutMs) {
    const state = getState()
    if (state.state === 'playing' || state.state === 'error' || state.state === 'idle') {
      return { state: state.state, title: state.title, startedAt: state.startedAt }
    }
    await new Promise(r => setTimeout(r, 100))
  }
  // Timeout — return whatever state we have
  return { state: getState().state, title: getState().title, startedAt: getState().startedAt }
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
