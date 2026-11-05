import type { FastifyInstance } from 'fastify'
import { getZoneInfo, setZone, isZone, handleSpotifyPlayerEvent } from './zone.js'
import { errorHandlerFor } from './errorMapping.js'

/**
 * Register the output-zone routes: GET/POST /output/zone and the librespot
 * player-event hook POST /spotify/event.
 */
export function registerZoneRoutes(app: FastifyInstance): void {
  // GET /output/zone — current active content zone (speaker-zones).
  // Returns the effective zone, the persisted preference, and whether a sink
  // is currently live (active:false when PipeWire is unavailable).
  app.get('/output/zone', async (_req, reply) => {
    return reply.status(200).send(getZoneInfo())
  })

  // POST /output/zone { zone } — switch the active content zone. Re-routes
  // in-flight content (no player restart), persists the choice, returns the
  // new zone. Unknown zone → 400. Unreachable living-room receiver → 503 with
  // a zone_unreachable envelope the voice skill speaks.
  app.post<{ Body: { zone?: unknown } }>('/output/zone', { errorHandler: errorHandlerFor('internal') }, async (req, reply) => {
    const zone = req.body?.zone
    if (!isZone(zone)) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'zone must be "kitchen" or "living_room"' } })
    }
    const result = await setZone(zone)
    if (result.ok) {
      return reply.status(200).send({ ok: true, zone: result.zone })
    }
    const kind = result.reason === 'unreachable' ? 'zone_unreachable' : 'pipewire_unavailable'
    const message = result.reason === 'unreachable'
      ? 'cannot reach the living room speaker'
      : 'audio engine unavailable'
    return reply.status(503).send({ ok: false, zone: result.zone, error: { kind, message } })
  })

  // POST /spotify/event { event } — librespot's --onevent hook (task 4.13).
  // The hook fires on EVERY player event; only the content-lifecycle ones
  // matter here ('playing' brings the living-room session up + routes the
  // stream, 'paused'/'stopped' tear it down unless mpv still owns it). Other
  // events are acknowledged with 204 so librespot never logs hook failures.
  app.post<{ Body: { event?: unknown } }>('/spotify/event', async (req, reply) => {
    const event = req.body?.event
    if (typeof event !== 'string') {
      return reply.status(400).send({ error: { kind: 'validation', message: 'event must be a string' } })
    }
    if (event !== 'playing' && event !== 'paused' && event !== 'stopped') {
      return reply.status(204).send()
    }
    // Log the event name so an incident (e.g. a silent `paused` restore after an
    // auto-resume) doesn't depend on inferring it from response latency — the
    // 2026-11-04 false-`ok` in librespot-connect-session-drift/02.
    req.log.info({ event }, 'librespot player event')
    await handleSpotifyPlayerEvent(event)
    return reply.status(200).send({ ok: true })
  })
}
