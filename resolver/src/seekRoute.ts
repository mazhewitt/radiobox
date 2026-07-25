import type { FastifyInstance } from 'fastify'
import { seekPlayback } from './playback.js'
import type { SeekMode } from './seek.js'

/**
 * Register POST /seek — seek playback position.
 * Absolute mode: { position_s: number } → mpv IPC `seek <n> absolute`
 * Relative mode: { position_s: number, mode: "relative_back_from_live" } →
 *   if mpv is on master live URL: kill+restart on shim URL, seek to live edge - n
 *   if mpv is already on shim URL: pure mpv IPC `seek -<n> relative`
 * Live-edge mode: { mode: "live_edge" } →
 *   if mpv is on shim URL: kill+restart on master live URL (swapped: true)
 *   if mpv is already on master: no-op (swapped: false)
 * Returns HTTP 409 when no playback is active, or no_active_live_playback for live_edge.
 * Returns HTTP 200 with ok:false when seek exceeds the live buffer (seek_out_of_buffer).
 */
export function registerSeekRoute(app: FastifyInstance): void {
  app.post('/seek', {
    schema: {
      body: {
        type: 'object',
        properties: {
          position_s: { type: 'integer', minimum: 0, maximum: 100000 },
          delta_s: { type: 'integer', minimum: -100000, maximum: 100000 },
          mode: { type: 'string', enum: ['relative_back_from_live', 'live_edge', 'relative_on_demand', 'relative_within_buffer'] },
        },
      },
    },
  }, async (req, reply) => {
    const { position_s, delta_s, mode } = req.body as { position_s?: number; delta_s?: number; mode?: string }
    const seekMode: SeekMode = mode === 'relative_back_from_live'
      ? 'relative_back_from_live'
      : mode === 'live_edge'
        ? 'live_edge'
        : mode === 'relative_on_demand'
          ? 'relative_on_demand'
          : mode === 'relative_within_buffer'
            ? 'relative_within_buffer'
            : 'absolute'
    // position_s is required for absolute and relative_back_from_live; omittable for live_edge.
    // delta_s is required for relative_on_demand and relative_within_buffer.
    if ((seekMode === 'relative_on_demand' || seekMode === 'relative_within_buffer')) {
      if (typeof delta_s !== 'number') {
        return reply.status(400).send({ error: { kind: 'validation', message: 'delta_s required' } })
      }
    } else if (seekMode !== 'live_edge' && typeof position_s !== 'number') {
      return reply.status(400).send({ error: { kind: 'validation', message: 'position_s required' } })
    }
    try {
      const result = await seekPlayback(position_s, seekMode, delta_s)
      if (!result.ok && (result.error?.kind === 'no_active_playback' || result.error?.kind === 'no_active_live_playback' || result.error?.kind === 'wrong_kind')) {
        return reply.status(409).send({ ok: false, error: result.error })
      }
      const wire: Record<string, unknown> = { ok: result.ok }
      if (result.positionS !== undefined) wire.position_s = result.positionS
      if (result.rewoundS !== undefined) wire.rewound_s = result.rewoundS
      if (result.swapped !== undefined) wire.swapped = result.swapped
      if (result.clamped !== undefined) wire.clamped = result.clamped
      if (result.status !== undefined) wire.status = result.status
      if (seekMode === 'live_edge') wire.mode = 'live_edge'
      if (result.error) {
        const err: Record<string, unknown> = { kind: result.error.kind }
        if (result.error.bufferedS !== undefined) err.buffered_s = result.error.bufferedS
        if (result.error.message !== undefined) err.message = result.error.message
        if (result.error.expected !== undefined) err.expected = result.error.expected
        wire.error = err
      }
      return reply.status(200).send(wire)
    } catch (err) {
      return reply.status(500).send({ error: { kind: 'internal', message: String(err) } })
    }
  })
}
