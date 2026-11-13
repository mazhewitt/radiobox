import type { FastifyInstance } from 'fastify'
import { catalogMatch } from './mergedSearch.js'

/**
 * Register `GET /catalog/match?q=<text>` — a read-only, no-I/O probe against
 * the already-loaded in-memory podcast-directory catalog and programmes index
 * (the body carries `source`). It sits on the
 * latency-critical voice routing path: it never starts a browser and never
 * issues an outbound HTTP request.
 *
 * The endpoint returns the raw score on every hit — the caller (the
 * orchestrator's index probe) owns the HIGH_CONFIDENCE threshold decision.
 */
export function registerCatalogMatchRoute(app: FastifyInstance): void {
  app.get('/catalog/match', async (req, reply) => {
    // Fastify parses a repeated key (?q=a&q=b) into an array, so `q` is only
    // usable when it is a single non-blank string — anything else is a 400
    // before the scan, never a 500 from calling .trim() on an array.
    const { q } = req.query as { q?: unknown }
    if (typeof q !== 'string' || !q.trim()) {
      return reply.status(400).send({
        error: { kind: 'validation', message: 'q must be a single non-empty query string' },
      })
    }
    const result = catalogMatch(q)
    return reply.status(200).send(result)
  })
}
