import type { FastifyInstance } from 'fastify'
import { buildShimManifest } from './liveShim.js'
import { LIVE_SHIM_ROUTE } from './urls.js'
import { errorMessage } from './fetchUtil.js'

// ── /live-shim/:stationId.m3u8 ───────────────────────────────────────────────
// Loopback-only endpoint. Returns a VOD-shaped rewrite of BBC's .rewind.m3u8
// so that mpv can seek through ~6 h of broadcast history.
// Loopback guard limits callers to the resolver-network namespace (mpv in
// this container, plus any sibling container joined via `container:` netns —
// notably the chromium browser). External hosts cannot reach this URL.
// Fastify trustProxy is unset, so req.ip resolves to the socket peer and
// cannot be spoofed via X-Forwarded-For.

// All current catalog station IDs match this regex (underscores + lowercase
// only; see resolver/src/catalog.ts). Extend to include hyphens if a future
// BBC station ID introduces one.
const STATION_ID_RE = /^[a-z0-9_]+$/

export function registerLiveShimRoute(app: FastifyInstance): void {
  app.get(LIVE_SHIM_ROUTE, async (req, reply) => {
    const ip = req.ip
    if (ip !== '127.0.0.1' && ip !== '::1' && ip !== '::ffff:127.0.0.1') {
      return reply.status(403).send({ error: 'forbidden' })
    }

    const { stationId } = req.params as { stationId: string }
    if (!STATION_ID_RE.test(stationId)) {
      return reply.status(404).send({ error: 'not found' })
    }

    try {
      // The session's feed rides on the shim URL as `?feed=ww` (degraded mode);
      // anything else, including no query, is the UK feed.
      const feed = (req.query as { feed?: string } | undefined)?.feed === 'ww' ? 'ww' : 'uk'
      const manifest = await buildShimManifest(stationId, feed)
      return reply
        .status(200)
        .header('Content-Type', 'application/vnd.apple.mpegurl')
        .send(manifest)
    } catch (err: any) {
      req.log.error(err)
      return reply.status(502).send({ error: errorMessage(err) })
    }
  })
}
