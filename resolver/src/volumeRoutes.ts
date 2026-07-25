import type { FastifyInstance } from 'fastify'
import { duckPlayback, restorePlayback } from './playback.js'
import { setHostVolume, setHostVolumeAbsolute } from './hostVolume.js'
import { getEffectiveZone } from './zone.js'

/**
 * Register the volume routes: POST /volume/duck, /volume/restore, /volume/host.
 */
export function registerVolumeRoutes(app: FastifyInstance): void {
  // POST /volume/duck — voice-timers §4.4. Attenuate by `delta_db` while
  // a chime plays. MUST NOT pause mpv (Decision 3): live HLS keeps
  // rotating so the listener returns to the same point in the broadcast.
  app.post<{ Body: { delta_db?: number } }>('/volume/duck', async (req, reply) => {
    try {
      const deltaDb = typeof req.body?.delta_db === 'number' ? req.body.delta_db : 20
      const result = await duckPlayback(deltaDb)
      // voice-timers debug: log the actual response so we can correlate
      // with restore behaviour during a chime fire.
      app.log.info({ msg: 'volume/duck result', result })
      return reply.status(200).send(result)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /volume/restore — voice-timers §4.4. Undo a prior duck.
  app.post('/volume/restore', async (_req, reply) => {
    try {
      const result = await restorePlayback()
      app.log.info({ msg: 'volume/restore result', result })
      return reply.status(200).send(result)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })

  // POST /volume/host — adjust the host ALSA Master volume.
  // This is separate from the mpv per-instance volume knob (duck/restore).
  // Accepts exactly one of:
  //   { delta_percent: integer }    signed delta in [-100, 100]
  //   { absolute_percent: integer } absolute target in [0, 100]
  // Returns: { volume_percent: integer, clamped: boolean }
  app.post('/volume/host', {
    schema: {
      body: {
        type: 'object',
        properties: {
          delta_percent: { type: 'integer', minimum: -100, maximum: 100 },
          absolute_percent: { type: 'integer', minimum: 0, maximum: 100 },
        },
        additionalProperties: false,
      },
    },
  }, async (req, reply) => {
    const body = req.body as { delta_percent?: number; absolute_percent?: number }
    const hasDelta = body.delta_percent !== undefined
    const hasAbsolute = body.absolute_percent !== undefined
    if ((hasDelta && hasAbsolute) || (!hasDelta && !hasAbsolute)) {
      return reply.status(400).send({ error: { kind: 'validation', message: 'exactly one of delta_percent or absolute_percent required' } })
    }
    try {
      const result = hasDelta
        ? await setHostVolume(body.delta_percent!)
        : await setHostVolumeAbsolute(body.absolute_percent!)
      return reply.status(200).send({
        volume_percent: result.volumePercent,
        clamped: result.clamped,
      })
    } catch (err) {
      // Diagnostic accuracy: the living_room path calls the pyatv sidecar, not amixer.
      const kind = getEffectiveZone() === 'living_room' ? 'airplay_sidecar_failed' : 'amixer_failed'
      return reply.status(500).send({ error: { kind, message: String(err) } })
    }
  })
}
