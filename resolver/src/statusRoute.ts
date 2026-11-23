import type { FastifyInstance } from 'fastify'
import { getPage } from './browser.js'
import { getSessionInfo } from './auth.js'

/**
 * Register GET /status: session (auth), page (url/title) and the resolver's
 * in-memory mpv playback state. 503 {error} when the browser is unavailable.
 *
 * The playback state reader is injected (index.ts passes playback.getState) so
 * this module does not add a playback.js importer (see playbackSeamRatchet).
 */
export function registerStatusRoute(app: FastifyInstance, getPlaybackState: () => unknown): void {
  app.get('/status', async (_req, reply) => {
    const session = getSessionInfo()
    let page
    try {
      page = await getPage()
    } catch (err: any) {
      return reply.status(503).send({ error: err.message ?? 'browser unavailable' })
    }
    const playback = getPlaybackState()
    return { session, page: { url: page.url(), title: await page.title() }, playback }
  })
}
