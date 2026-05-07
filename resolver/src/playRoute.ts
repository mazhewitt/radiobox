import type { FastifyInstance } from 'fastify'
import { withSpan } from './span.js'
import { startPlayback, stopPlayback, pausePlayback, unpausePlayback, getState, initAudioOut, initPlaybackDevice, ContentRef } from './playback.js'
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
 * Wait for the playback state to be 'playing' or 'error', or timeout.
 * Emits a resolver.mpv.first_playing span with timeout_ms and poll_count.
 */
async function waitForPlayingOrError(timeoutMs: number): Promise<{ state: string; title?: string; startedAt?: string }> {
  const spanAttrs: Record<string, unknown> = { timeout_ms: timeoutMs, poll_count: 0 }
  return withSpan('resolver.mpv.first_playing', spanAttrs, async () => {
    let pollCount = 0
    const start = Date.now()
    while (Date.now() - start < timeoutMs) {
      const state = getState()
      if (state.state === 'playing' || state.state === 'error' || state.state === 'idle') {
        spanAttrs.poll_count = pollCount
        return { state: state.state, title: state.title, startedAt: state.startedAt }
      }
      await new Promise(r => setTimeout(r, 100))
      pollCount++
    }
    spanAttrs.poll_count = pollCount
    const s = getState()
    return { state: s.state, title: s.title, startedAt: s.startedAt }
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
