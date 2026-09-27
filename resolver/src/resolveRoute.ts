import type { FastifyInstance } from 'fastify'
import { maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { CHOSEN_CANDIDATE_BODY_SCHEMA, resolveChosenCandidate, type ChosenCandidateBody } from './chosenCandidate.js'
import { ResolverError, ResolveKind } from './types.js'
import type { Resolver } from './resolver/index.js'
import { errorMessage } from './fetchUtil.js'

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
  return new ResolverError('upstream_bad', 502, errorMessage(err))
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
      body: CHOSEN_CANDIDATE_BODY_SCHEMA,
    },
  }, async (req, reply) => {
    try {
      const resolved = await resolveChosenCandidate(resolver, req.body as ChosenCandidateBody)
      return reply.status(200).send({
        tier: resolved.tier,
        title: resolved.title,
        stream_url: resolved.stream_url,
        programme_id: resolved.programme_id ?? null,
        episode_pid: resolved.episode_pid ?? null,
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
