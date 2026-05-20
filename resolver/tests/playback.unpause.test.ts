import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'
import { registerPlayRoute } from '../src/playRoute.js'
import { makeStubResolver } from './helpers/stubResolver.js'
import { initAudioOut, stopPlayback, getState } from '../src/playback.js'

describe('POST /unpause', () => {
  let app: ReturnType<typeof Fastify>

  beforeEach(async () => {
    initAudioOut('null')
    app = Fastify({ logger: false })
    registerPlayRoute(app, { resolver: makeStubResolver() })
    await app.ready()
  })

  afterEach(async () => {
    try { await stopPlayback() } catch { /* ignore */ }
    await app.close()
  })

  it('returns HTTP 200 with {state: "idle"} when no mpv process is alive', async () => {
    const res = await app.inject({
      method: 'POST',
      url: '/unpause',
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.state).toBe('idle')
  })

  it('returns HTTP 200 with {state: "idle"} when no playback is active', async () => {
    // Ensure state is idle before unpause
    const stateBefore = getState()
    expect(stateBefore.state).toBe('idle')

    const res = await app.inject({
      method: 'POST',
      url: '/unpause',
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.state).toBe('idle')
  })
})