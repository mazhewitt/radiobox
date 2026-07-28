import type { FastifyInstance } from 'fastify'
import { maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { type Candidate } from './resolver/vpidExtraction.js'
import { ResolverError, ResolveKind } from './types.js'
import type { Resolver } from './resolver/index.js'

interface ResolveBody {
  kind: ResolveKind
  name: string
}

interface CandidatesBody {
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
  return new ResolverError('upstream_bad', 502, err instanceof Error ? err.message : String(err))
}

function errorPayload(err: ResolverError) {
  return {
    error: {
      kind: err.kind,
      message: err.message,
      ...(err.kind === 'tier_exhausted' ? { tried: err.tried ?? [] } : {}),
    },
  }
}

export function registerResolveRoute(app: FastifyInstance, deps: { resolver: Resolver }): void {
  const { resolver } = deps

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
      const result = await resolver.searchAudio(body.name)
      return reply.status(200).send({ query: body.name, candidates: result.candidates })
    } catch (err) {
      const mapped = withRecovery(reply, err)
      return reply.status(mapped.status).send(errorPayload(mapped))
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
      return reply.status(mapped.status).send(errorPayload(mapped))
    }
  })

  // ── POST /resolve — single-call path ──
  app.post('/resolve', {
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
    const body = req.body as ResolveBody
    if (!body?.kind || typeof body?.name !== 'string' || !body.name.trim()) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'Request body must include kind and name' } })
    }

    try {
      const query = body.kind === 'live_radio'
        ? { kind: 'live_radio' as const, name: body.name }
        : { kind: 'audio_search' as const, name: body.name }
      const resolved = await resolver.resolveContent(query)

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
      return reply.status(mapped.status).send(errorPayload(mapped))
    }
  })
}
