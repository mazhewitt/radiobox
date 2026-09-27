import type { FastifyInstance } from 'fastify'
import { CHOSEN_CANDIDATE_BODY_SCHEMA, resolveChosenCandidate, type ChosenCandidateBody } from './chosenCandidate.js'
import { ResolveKind } from './types.js'
import type { Resolver } from './resolver/index.js'
import { errorHandlerFor } from './errorMapping.js'

interface ResolveBody {
  kind: ResolveKind
  name: string
}

interface CandidatesBody {
  name: string
}

export function registerResolveRoute(app: FastifyInstance, deps: { resolver: Resolver }): void {
  const { resolver } = deps

  // ── POST /resolve/candidates — return candidate list for orchestrator-side ranking ──
  app.post('/resolve/candidates', {
    errorHandler: errorHandlerFor('resolve'),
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
    const result = await resolver.searchAudio(body.name)
    return reply.status(200).send({ query: body.name, candidates: result.candidates })
  })

  // ── POST /resolve/chosen — resolve a pre-selected candidate to stream URL ──
  app.post('/resolve/chosen', {
    errorHandler: errorHandlerFor('resolve'),
    schema: {
      body: CHOSEN_CANDIDATE_BODY_SCHEMA,
    },
  }, async (req, reply) => {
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
  })

  // ── POST /resolve — single-call path ──
  app.post('/resolve', {
    errorHandler: errorHandlerFor('resolve'),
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
  })
}
