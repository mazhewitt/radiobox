import type { FastifyInstance } from 'fastify'
import { getPage, getBrowserStatus, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { handleLoginRedirect } from './auth.js'
import { getVpnReadiness } from './vpn.js'
import { searchCandidates, resolveOnDemand, Candidate, ResolveNotFoundError } from './resolver.js'
import { resolvePodcastId, resolveStationId } from './catalog.js'
import { resolvePodcast as resolvePodcastRss } from './tiers/tier1Rss.js'
import {
  resolveLiveRadio as resolveLiveRadioTier2,
  resolveLiveViaMediaSelector,
  resolveOnDemand as resolveOnDemandTier2,
} from './tiers/tier2MediaSelector.js'
import { Resolved, ResolverError, ResolveKind, TriedTier } from './types.js'
import { getCookieHeader } from './cookieJar.js'
import { gotoDomContentLoaded } from './navigation.js'

interface ResolveBody {
  kind: ResolveKind
  name: string
}

interface CandidatesBody {
  name: string
}

// Strip low-value tokens before scoring.
const STOP_WORDS = new Set(['the', 'a', 'an', 'programme', 'show', 'podcast', 'radio', 'bbc', 'series'])

function normalizeForScore(s: string): string {
  return s
    .toLowerCase()
    .replace(/[^a-z0-9\s]/g, ' ')
    .split(/\s+/)
    .filter(t => t.length > 0 && !STOP_WORDS.has(t))
    .join(' ')
}

/**
 * Thin token-overlap scoring for the single-call wrapper path.
 * Returns a value in [0, 1]. The heavyweight scoring lives orchestrator-side.
 */
export function scoreTitle(query: string, title: string): number {
  const qTokens = new Set(normalizeForScore(query).split(/\s+/).filter(Boolean))
  const tTokens = normalizeForScore(title).split(/\s+/).filter(Boolean)
  if (qTokens.size === 0) return 0
  const matches = tTokens.filter(t => qTokens.has(t)).length
  return matches / qTokens.size
}

function pickBestCandidate(query: string, candidates: Candidate[]): Candidate | null {
  if (candidates.length === 0) return null
  let best: Candidate | null = null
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

function withRecovery(reply: any, err: unknown): ResolverError {
  const recoveryMessage = maybeScheduleBrowserRecovery(err)
  if (recoveryMessage) {
    reply.raw.once('finish', () => scheduleBrowserRecoveryExit())
    return new ResolverError('browser_unavailable', 503, recoveryMessage)
  }

  if (err instanceof ResolverError) {
    return err
  }
  if (err instanceof ResolveNotFoundError) {
    return new ResolverError('unknown_entity', 404, err.message)
  }
  return new ResolverError('upstream_bad', 502, err instanceof Error ? err.message : String(err))
}

export async function ensureVpnReady(kind: ResolveKind): Promise<void> {
  if (kind === 'podcast') {
    return
  }

  const vpn = await getVpnReadiness()
  if (!vpn.connected || vpn.detected_country !== 'GB') {
    throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
  }
}

function ensureBrowserReady(): void {
  const browser = getBrowserStatus()
  if (browser.state !== 'ready') {
    throw new ResolverError(
      'browser_unavailable',
      503,
      browser.lastError ?? `Browser unavailable (state=${browser.state})`,
    )
  }
}

async function resolvePodcast(name: string, tried: TriedTier[]): Promise<Resolved> {
  const programmeId = resolvePodcastId(name)
  if (!programmeId) {
    throw new ResolverError('unknown_entity', 404, `Unknown podcast '${name}'`)
  }

  try {
    return await resolvePodcastRss(programmeId, name)
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier1', reason: mapped.message })
  }

  await ensureVpnReady('podcast')
  ensureBrowserReady()

  try {
    const page = await getPage()
    const candidates = await searchCandidates(page, name)
    const chosen = pickBestCandidate(name, candidates)
    if (!chosen) {
      throw new ResolveNotFoundError(`No matching programme found for query: ${name}`)
    }
    const metadata = await resolveOnDemand(page, chosen)
    const cookieHeader = await getCookieHeader()
    const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title, cookieHeader)
    return { ...resolved, programme_id: metadata.id }
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `All podcast tiers failed for '${name}'`, tried)
  }
}

async function resolveLiveRadio(name: string, tried: TriedTier[]): Promise<Resolved> {
  const stationId = resolveStationId(name)
  if (!stationId) {
    throw new ResolverError('unknown_entity', 404, `Unknown station '${name}'`)
  }

  await ensureVpnReady('live_radio')

  try {
    return await resolveLiveRadioTier2(stationId, name)
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier2', reason: mapped.message })
  }

  ensureBrowserReady()

  try {
    const page = await getPage()
    const url = `https://www.bbc.co.uk/sounds/play/live/${stationId}`
    await gotoDomContentLoaded(page, url)
    await handleLoginRedirect(page, url)

    const cookieHeader = await getCookieHeader()
    return await resolveLiveViaMediaSelector(stationId, name, cookieHeader)
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `All live-radio tiers failed for '${name}'`, tried)
  }
}

/**
 * Single-call on-demand resolver: searches, picks best candidate deterministically,
 * then resolves VPID. Used by direct callers of POST /resolve.
 */
async function resolveOnDemandSingleCall(name: string, tried: TriedTier[]): Promise<Resolved> {
  await ensureVpnReady('on_demand')
  ensureBrowserReady()

  const page = await getPage()
  const candidates = await searchCandidates(page, name)
  const chosen = pickBestCandidate(name, candidates)
  if (!chosen) {
    throw new ResolveNotFoundError(`No matching programme found for query: ${name}`)
  }
  const metadata = await resolveOnDemand(page, chosen)
  const cookieHeader = await getCookieHeader()

  try {
    const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title, cookieHeader)
    return {
      ...resolved,
      programme_id: metadata.id,
    }
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    if (mapped.kind === 'upstream_bad' && mapped.message.includes('selectionunavailable')) {
      await handleLoginRedirect(page, metadata.url)
      const refreshedCookies = await getCookieHeader()
      const retried = await resolveOnDemandTier2(metadata.vpid, metadata.title, refreshedCookies)
      return {
        ...retried,
        programme_id: metadata.id,
      }
    }

    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `All on-demand tiers failed for '${name}'`, tried)
  }
}

/**
 * Resolve a chosen on-demand candidate (href already selected by the orchestrator)
 * and return the VPID + stream URL. Used by the orchestrator-driven 2-step flow.
 */
async function resolveChosenCandidate(candidate: Candidate, tried: TriedTier[]): Promise<Resolved> {
  await ensureVpnReady('on_demand')
  ensureBrowserReady()

  const page = await getPage()
  const metadata = await resolveOnDemand(page, candidate)
  const cookieHeader = await getCookieHeader()

  try {
    const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title, cookieHeader)
    return {
      ...resolved,
      programme_id: metadata.id,
    }
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    if (mapped.kind === 'upstream_bad' && mapped.message.includes('selectionunavailable')) {
      await handleLoginRedirect(page, metadata.url)
      const refreshedCookies = await getCookieHeader()
      const retried = await resolveOnDemandTier2(metadata.vpid, metadata.title, refreshedCookies)
      return {
        ...retried,
        programme_id: metadata.id,
      }
    }

    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }
}

export function registerResolveRoute(app: FastifyInstance): void {
  // ── POST /resolve/candidates — return candidate list for orchestrator-side ranking ──
  app.post('/resolve/candidates', {
    schema: {
      body: {
        type: 'object',
        required: ['name'],
        additionalProperties: false,
        properties: {
          name: { type: 'string', minLength: 1 },
        },
      },
    },
  }, async (req, reply) => {
    const body = req.body as CandidatesBody
    try {
      await ensureVpnReady('on_demand')
      ensureBrowserReady()
      const page = await getPage()
      const candidates = await searchCandidates(page, body.name)
      return reply.status(200).send({ query: body.name, candidates })
    } catch (err) {
      const mapped = withRecovery(reply, err)
      return reply.status(mapped.status).send({
        error: { kind: mapped.kind, message: mapped.message },
      })
    }
  })

  // ── POST /resolve/chosen — resolve a pre-selected candidate to stream URL ──
  app.post('/resolve/chosen', {
    schema: {
      body: {
        type: 'object',
        required: ['programme_id', 'title', 'href'],
        additionalProperties: false,
        properties: {
          programme_id: { type: 'string', minLength: 1 },
          title: { type: 'string', minLength: 1 },
          href: { type: 'string', minLength: 1 },
        },
      },
    },
  }, async (req, reply) => {
    const candidate = req.body as Candidate
    const tried: TriedTier[] = []
    try {
      const resolved = await resolveChosenCandidate(candidate, tried)
      return reply.status(200).send({
        tier: resolved.tier,
        title: resolved.title,
        stream_url: resolved.stream_url,
        programme_id: resolved.programme_id ?? null,
        vpid: resolved.vpid ?? null,
        expires_at: resolved.expires_at ?? null,
      })
    } catch (err) {
      const mapped = withRecovery(reply, err)
      const payload = {
        error: {
          kind: mapped.kind,
          message: mapped.message,
          ...(mapped.kind === 'tier_exhausted' ? { tried: mapped.tried ?? [] } : {}),
        },
      }
      return reply.status(mapped.status).send(payload)
    }
  })

  // ── POST /resolve — single-call path (backward-compat) ──
  app.post('/resolve', {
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
    const body = req.body as ResolveBody
    if (!body?.kind || typeof body?.name !== 'string' || !body.name.trim()) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'Request body must include kind and name' } })
    }

    const tried: TriedTier[] = []

    try {
      let resolved: Resolved
      if (body.kind === 'live_radio') {
        resolved = await resolveLiveRadio(body.name, tried)
      } else if (body.kind === 'podcast') {
        resolved = await resolvePodcast(body.name, tried)
      } else {
        resolved = await resolveOnDemandSingleCall(body.name, tried)
      }

      return reply.status(200).send({
        tier: resolved.tier,
        title: resolved.title,
        stream_url: resolved.stream_url,
        programme_id: resolved.programme_id ?? null,
        vpid: resolved.vpid ?? null,
        expires_at: resolved.expires_at ?? null,
      })
    } catch (err) {
      const mapped = withRecovery(reply, err)
      const payload = {
        error: {
          kind: mapped.kind,
          message: mapped.message,
          ...(mapped.kind === 'tier_exhausted' ? { tried: mapped.tried ?? [] } : {}),
        },
      }
      return reply.status(mapped.status).send(payload)
    }
  })
}
