/**
 * /snapshot and /evaluate are debug-only: they register only when the
 * resolver is started with RADIOBOX_RESOLVER_DEBUG_ROUTES=1 (index.ts reads
 * the env once and passes `debugRoutes`). Off → Fastify's normal 404.
 */
import { describe, it, expect, vi } from 'vitest'
import Fastify from 'fastify'

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage: vi.fn(async () => ({
    locator: () => ({ ariaSnapshot: async () => '- main' }),
    evaluate: async () => 42,
  })),
}))

import { registerBrowserRoutes } from '../../src/browserRoutes.js'

async function build(debugRoutes: boolean) {
  const app = Fastify()
  registerBrowserRoutes(app, { debugRoutes })
  await app.ready()
  return app
}

describe('debug-only browser routes', () => {
  it('registers /snapshot and /evaluate when debugRoutes is on', async () => {
    const app = await build(true)
    const snap = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: 'main' } })
    const ev = await app.inject({ method: 'POST', url: '/evaluate', payload: { script: '1' } })
    expect(snap.statusCode).not.toBe(404)
    expect(ev.statusCode).toBe(200)
    expect(ev.json()).toEqual({ result: 42 })
  })

  it('omits /snapshot and /evaluate (404) when debugRoutes is off', async () => {
    const app = await build(false)
    const snap = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: 'main' } })
    const ev = await app.inject({ method: 'POST', url: '/evaluate', payload: { script: '1' } })
    expect(snap.statusCode).toBe(404)
    expect(ev.statusCode).toBe(404)
  })

  it('keeps the non-debug browser routes registered when debugRoutes is off', async () => {
    const app = await build(false)
    expect(app.hasRoute({ method: 'POST', url: '/navigate' })).toBe(true)
    expect(app.hasRoute({ method: 'POST', url: '/action' })).toBe(true)
    expect(app.hasRoute({ method: 'POST', url: '/search' })).toBe(true)
    expect(app.hasRoute({ method: 'GET', url: '/resolve/on-demand' })).toBe(true)
  })
})
