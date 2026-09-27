import type { FastifyError, FastifyReply, FastifyRequest } from 'fastify'
import { maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { ResolveNotFoundError } from './resolver/vpidExtraction.js'
import { ResolverError } from './types.js'
import { errorMessage } from './fetchUtil.js'

/**
 * The one place a thrown route error becomes an HTTP response. Each route
 * names its mapping via the route-level `errorHandler` option
 * (`errorHandler: errorHandlerFor('resolve')`). The mappings differ on
 * purpose — they are the per-route wire behaviour that existed before this
 * was centralised (architecture-debt-survey 08, seam R3) and are pinned by
 * tests/unit/routeErrorMapping.test.ts:
 *
 * - `browser`   raw browser routes: 502 `{error}`, browser-recovery exit on a
 *               fatal Chromium error, logged at error level.
 * - `onDemand`  as `browser`, but `ResolveNotFoundError` → 404 `{error}`, unlogged.
 * - `search`    502 `{error: err.message}`, logged; NO browser recovery.
 * - `resolve`   `ResolverError` envelope; fatal Chromium error → 503
 *               `browser_unavailable` + recovery exit; else 502 `upstream_bad`.
 * - `playback`  `ResolverError` envelope; else 502 `upstream_bad`; NO recovery.
 * - `schedules` `ResolverError` `{kind, message}` (never `tried`); else 500 `internal`.
 * - `internal`  500 `{error: {kind: 'internal', message: String(err)}}`.
 */
export type ErrorMapping = 'browser' | 'onDemand' | 'search' | 'resolve' | 'playback' | 'schedules' | 'internal'

type Reply = FastifyReply

/** `{error: {kind, message, tried?}}` keyed on `ResolverError.kind`: only `tier_exhausted` carries `tried`. */
function resolverErrorBody(err: ResolverError, withTried: boolean) {
  return {
    error: {
      kind: err.kind,
      message: err.message,
      ...(withTried && err.kind === 'tier_exhausted' ? { tried: err.tried ?? [] } : {}),
    },
  }
}

/** Fatal Chromium error → recovery message, with the resolver exit armed for after the reply is flushed. */
function recoverBrowser(reply: Reply, err: unknown): string | null {
  const recoveryMessage = maybeScheduleBrowserRecovery(err)
  if (recoveryMessage) reply.raw.once('finish', () => scheduleBrowserRecoveryExit())
  return recoveryMessage
}

const MAPPINGS: Record<ErrorMapping, (err: unknown, req: FastifyRequest, reply: Reply) => Reply> = {
  browser(err, req, reply) {
    req.log.error(err)
    const recoveryMessage = recoverBrowser(reply, err)
    return reply.status(502).send({ error: recoveryMessage ?? errorMessage(err) })
  },
  onDemand(err, req, reply) {
    if (err instanceof ResolveNotFoundError) {
      return reply.status(404).send({ error: err.message })
    }
    return MAPPINGS.browser(err, req, reply)
  },
  search(err: any, req, reply) {
    req.log.error(err)
    return reply.status(502).send({ error: err.message })
  },
  resolve(err, _req, reply) {
    const recoveryMessage = recoverBrowser(reply, err)
    const mapped = recoveryMessage
      ? new ResolverError('browser_unavailable', 503, recoveryMessage)
      : err instanceof ResolverError ? err : new ResolverError('upstream_bad', 502, errorMessage(err))
    return reply.status(mapped.status).send(resolverErrorBody(mapped, true))
  },
  playback(err, _req, reply) {
    if (err instanceof ResolverError) {
      return reply.status(err.status).send(resolverErrorBody(err, true))
    }
    return reply.status(502).send({ error: { kind: 'upstream_bad', message: errorMessage(err) } })
  },
  schedules(err, req, reply) {
    if (err instanceof ResolverError) {
      return reply.status(err.status).send(resolverErrorBody(err, false))
    }
    return MAPPINGS.internal(err, req, reply)
  },
  internal(err, _req, reply) {
    return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
  },
}

/**
 * Errors Fastify raised itself before the handler ran (schema validation,
 * body parsing). The per-route try/catch this replaces never saw these, so
 * they are rethrown to Fastify's default handler unchanged.
 */
function isFastifyRequestError(err: unknown): boolean {
  const e = err as Partial<FastifyError> | null
  return !!e && typeof e === 'object' && (e.validation !== undefined || (typeof e.code === 'string' && e.code.startsWith('FST_ERR_')))
}

/** Route-level `errorHandler` applying one named mapping to errors thrown by the handler. */
export function errorHandlerFor(mapping: ErrorMapping) {
  const map = MAPPINGS[mapping]
  return function mappedErrorHandler(err: FastifyError, req: FastifyRequest, reply: FastifyReply) {
    if (isFastifyRequestError(err)) throw err
    return map(err, req, reply)
  }
}
