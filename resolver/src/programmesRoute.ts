import type { FastifyInstance } from 'fastify'
import { fetchProgrammeFeed, type FeedItem } from './tiers/tier1Rss.js'
import { sameEdition, type EpisodeMemory } from './episodeMemory.js'
import { hasCatalogEntry } from './mergedSearch.js'
import { ResolverError } from './types.js'
import { errorMessage } from './fetchUtil.js'

/**
 * `GET /programmes/:programme_id/episodes` — the heard-aware episode listing
 * (design Decision 4).
 *
 * Tier-1-ONLY by construction: membership of the podcast-directory catalog is
 * the claim that an RSS feed exists, so an id outside it is a 404
 * `unknown_entity` and the feed is never fetched — there is no Tier 3 fallback
 * here.
 *
 * Feed items are cached for 60 s inside `fetchProgrammeFeed` itself, so this
 * route and the play path share ONE fetch per programme. The cache covers the
 * FEED ITEMS only: memory flags are joined fresh on every request, so an
 * episode that finished playing a second ago shows `heard: true` on a listing
 * served entirely from cache.
 */

const PROGRAMME_ID_RE = /^[bmpw][0-9a-z]{7}$/
const MAX_EPISODES = 50
const MAX_LIMIT = 2000

export interface ProgrammeCatalog {
  has(programmeId: string): boolean
}

export interface ProgrammesRouteDeps {
  memory: EpisodeMemory
  /** Catalog membership probe; defaults to the podcast-directory catalog. */
  catalog?: ProgrammeCatalog
}

/** Newest first; unknown `published_at` sinks below every dated item, feed order kept within ties. */
function byPublishedDesc(a: FeedItem, b: FeedItem): number {
  if (a.published_at === b.published_at) return 0
  if (a.published_at === null) return 1
  if (b.published_at === null) return -1
  return a.published_at < b.published_at ? 1 : -1
}

function errorPayload(err: ResolverError) {
  return { error: { kind: err.kind, message: err.message } }
}

export function registerProgrammesRoute(app: FastifyInstance, deps: ProgrammesRouteDeps): void {
  const { memory } = deps
  const catalog = deps.catalog ?? { has: hasCatalogEntry }

  app.get('/programmes/:programme_id/episodes', async (req, reply) => {
    const { programme_id: programmeId } = req.params as { programme_id: string }
    if (!PROGRAMME_ID_RE.test(programmeId)) {
      return reply.status(400).send({
        error: { kind: 'validation', message: `programme_id must match ${PROGRAMME_ID_RE.source}` },
      })
    }
    if (!catalog.has(programmeId)) {
      return reply.status(404).send({
        error: { kind: 'unknown_entity', message: `Programme ${programmeId} is not in the RSS catalog` },
      })
    }

    const { edition_of: editionOf, limit: limitParam } = req.query as {
      edition_of?: unknown
      limit?: unknown
    }

    // `?limit=` replaces the default cap so a topic search can span the whole
    // feed (design D15). Validated here rather than by a Fastify schema so the
    // failure carries this route's own `errorPayload` shape.
    let limit = MAX_EPISODES
    if (limitParam !== undefined) {
      const raw = typeof limitParam === 'string' ? limitParam.trim() : ''
      const parsed = /^\d+$/.test(raw) ? Number(raw) : NaN
      if (!Number.isInteger(parsed) || parsed < 1 || parsed > MAX_LIMIT) {
        return reply.status(400).send(
          errorPayload(
            new ResolverError('validation', 400, `limit must be an integer between 1 and ${MAX_LIMIT}`),
          ),
        )
      }
      limit = parsed
    }

    let items: FeedItem[]
    try {
      items = (await fetchProgrammeFeed(programmeId)).items
    } catch (err) {
      const mapped =
        err instanceof ResolverError
          ? err
          : new ResolverError('upstream_bad', 502, errorMessage(err))
      return reply.status(mapped.status).send(errorPayload(mapped))
    }

    // Items with no parseable pid can be neither played by pid nor remembered.
    let listed = items.filter((item): item is FeedItem & { episode_pid: string } => item.episode_pid !== null)

    if (typeof editionOf === 'string' && editionOf) {
      // Anchor lookup runs over the UNCAPPED feed; an anchor that is not in
      // the feed cannot define an edition, so the filter is simply dropped.
      const anchor = listed.find((item) => item.episode_pid === editionOf)
      if (anchor) {
        listed = listed.filter((item) => sameEdition(anchor, item))
      } else {
        req.log.debug({ programme_id: programmeId, edition_of: editionOf }, 'edition_of anchor not in feed; ignoring filter')
      }
    }

    // Cap AFTER the edition filter, so a filtered listing is `limit` of ITS
    // OWN edition rather than whatever survives the newest `limit` of the
    // whole feed.
    const episodes = [...listed]
      .sort(byPublishedDesc)
      .slice(0, limit)
      .map((item) => {
        const flags = memory.flags(item.episode_pid)
        return {
          episode_pid: item.episode_pid,
          title: item.title,
          subtitle: item.subtitle,
          description: item.description,
          published_at: item.published_at,
          duration_s: item.duration_s,
          heard: flags.heard,
          resume_from_s: flags.resume_from_s,
          last_played_at: flags.last_played_at,
        }
      })

    return reply.status(200).send({ programme_id: programmeId, episodes })
  })
}
