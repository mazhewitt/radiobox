import { randomUUID } from 'node:crypto'
import type { FastifyInstance } from 'fastify'
import { runWithTurnId } from './span.js'

/**
 * Open a turn_id scope for every inbound request: inherit `X-Radiobox-Turn`
 * when the caller sent one, otherwise mint a UUID v4 and mark spans
 * `turn_id_origin: "self"`.
 */
export function registerTurnIdHook(app: FastifyInstance): void {
  app.addHook('onRequest', (req, _reply, done) => {
    const headerTurnId = req.headers['x-radiobox-turn'] as string | undefined
    const turnId = headerTurnId ?? randomUUID()
    const origin: 'inherited' | 'self' = headerTurnId ? 'inherited' : 'self'
    runWithTurnId(turnId, origin, req.log, done)
  })
}
