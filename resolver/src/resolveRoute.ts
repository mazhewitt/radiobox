import type { FastifyInstance } from 'fastify'
import { getContext, getPage, getBrowserStatus, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { handleLoginRedirect } from './auth.js'
import { getVpnReadiness } from './vpn.js'
import { resolveOnDemand as resolveMetadata, ResolveNotFoundError } from './resolver.js'
import { resolvePodcastId, resolveStationId } from './catalog.js'
import { resolvePodcast as resolvePodcastRss } from './tiers/tier1Rss.js'
import {
  resolveLiveRadio as resolveLiveRadioTier2,
  resolveLiveViaMediaSelector,
  resolveOnDemand as resolveOnDemandTier2,
} from './tiers/tier2MediaSelector.js'
import { Resolved, ResolverError, ResolveKind, TriedTier } from './types.js'

interface ResolveBody {
  kind: ResolveKind
  name: string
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

async function getCookieHeader(): Promise<string | undefined> {
  const context = await getContext()
  const cookies = await context.cookies('https://www.bbc.co.uk')
  if (!cookies.length) {
    return undefined
  }
  return cookies.map((entry) => `${entry.name}=${entry.value}`).join('; ')
}

async function ensureVpnReady(kind: ResolveKind): Promise<void> {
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
    const metadata = await resolveMetadata(page, name)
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
    await page.goto(url, { waitUntil: 'domcontentloaded' })
    await handleLoginRedirect(page, url)

    const cookieHeader = await getCookieHeader()
    return await resolveLiveViaMediaSelector(stationId, name, cookieHeader)
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, String(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `All live-radio tiers failed for '${name}'`, tried)
  }
}

async function resolveOnDemand(name: string, tried: TriedTier[]): Promise<Resolved> {
  await ensureVpnReady('on_demand')
  ensureBrowserReady()

  const page = await getPage()
  const metadata = await resolveMetadata(page, name)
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

export function registerResolveRoute(app: FastifyInstance): void {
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
        resolved = await resolveOnDemand(body.name, tried)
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
