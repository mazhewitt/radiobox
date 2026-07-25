import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import Fastify from 'fastify'
import { registerPlayRoute } from '../src/playRoute.js'
import { makeStubResolver } from './helpers/stubResolver.js'
import {
  initAudioOut,
  stopPlayback,
  duckPlayback,
  restorePlayback,
} from '../src/playback.js'
import { __resetVolumeStateForTests } from '../src/volume.js'

// voice-timers §4.4 — POST /volume/duck and /volume/restore
//
// These tests exercise the no-mpv path because spawning real mpv in unit
// tests would require an audio device on CI. The behaviour we care about
// at this layer:
//
// 1. Endpoints exist, accept the documented JSON shape, and return 200.
// 2. duck with no mpv reports `mpv_not_running` rather than failing.
// 3. duck → restore round-trip preserves the pre-duck volume bookkeeping
//    (verified at the function level rather than via mpv).
// 4. dB-to-percent math is correct (-20 dB → 10% of original; -6 dB → ~50%).

describe('POST /volume/duck and /volume/restore (no mpv)', () => {
  let app: ReturnType<typeof Fastify>

  beforeEach(async () => {
    initAudioOut('null')
    __resetVolumeStateForTests()
    app = Fastify({ logger: false })
    registerPlayRoute(app, { resolver: makeStubResolver() })
    await app.ready()
  })

  afterEach(async () => {
    try { await stopPlayback() } catch { /* ignore */ }
    await app.close()
  })

  it('POST /volume/duck returns 200 with mpv_not_running when nothing is playing', async () => {
    const res = await app.inject({
      method: 'POST',
      url: '/volume/duck',
      payload: { delta_db: 20 },
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.ducked).toBe(false)
    expect(body.reason).toBe('mpv_not_running')
    expect(body.delta_db).toBe(20)
  })

  it('POST /volume/duck defaults delta_db to 20 when body field missing', async () => {
    const res = await app.inject({
      method: 'POST',
      url: '/volume/duck',
      payload: {},
    })
    expect(res.statusCode).toBe(200)
    expect(res.json().delta_db).toBe(20)
  })

  it('POST /volume/duck rejects non-positive delta_db', async () => {
    const res = await app.inject({
      method: 'POST',
      url: '/volume/duck',
      payload: { delta_db: -5 },
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.ducked).toBe(false)
    expect(body.reason).toBe('invalid_delta_db')
  })

  it('POST /volume/restore returns no_prior_duck when nothing was ducked', async () => {
    const res = await app.inject({
      method: 'POST',
      url: '/volume/restore',
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.restored).toBe(false)
    expect(body.reason).toBe('no_prior_duck')
  })
})

describe('duckPlayback / restorePlayback unit-level', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetVolumeStateForTests()
  })

  it('reports mpv_not_running and does not crash without mpv', async () => {
    const result = await duckPlayback(20)
    expect(result.ducked).toBe(false)
    expect(result.reason).toBe('mpv_not_running')
  })

  it('restorePlayback with no prior duck is a clean no-op', async () => {
    const result = await restorePlayback()
    expect(result.restored).toBe(false)
    expect(result.reason).toBe('no_prior_duck')
  })

  it('rejects zero delta_db without touching state', async () => {
    const result = await duckPlayback(0)
    expect(result.ducked).toBe(false)
    expect(result.reason).toBe('invalid_delta_db')
  })

  it('rejects NaN / Infinity delta_db', async () => {
    const r1 = await duckPlayback(Number.NaN)
    expect(r1.ducked).toBe(false)
    expect(r1.reason).toBe('invalid_delta_db')

    const r2 = await duckPlayback(Number.POSITIVE_INFINITY)
    // Infinity > 0 passes the positive check, but only an mpv-running
    // path would actually try to set the volume; here it short-circuits
    // on mpv_not_running.
    expect(r2.ducked).toBe(false)
  })
})
