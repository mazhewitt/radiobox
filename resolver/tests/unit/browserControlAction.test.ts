/**
 * browser-control: the generic /action route driven through the real
 * registerBrowserRoutes handler (not a test-local copy), with a stub page.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

// Accessible names of the links on the stub page, in document order.
const links = ['Desert Island Discs', 'Desert Island Discs: Castaway', 'In Our Time']

const clicks: string[] = []
const getByRole = vi.fn((role: string, opts: { name: string | RegExp }) => {
  const matches = role !== 'link'
    ? []
    : links.filter((n) => (opts.name instanceof RegExp ? opts.name.test(n) : n === opts.name))
  return {
    count: async () => matches.length,
    first: () => ({ click: async () => { clicks.push(`${role}:${matches[0]}`) } }),
  }
})

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage: vi.fn(async () => ({ getByRole })),
}))

import { registerBrowserRoutes } from '../../src/browserRoutes.js'

async function postAction(payload: { role: string; name: string }) {
  const app = Fastify()
  registerBrowserRoutes(app, { debugRoutes: false })
  await app.ready()
  return app.inject({ method: 'POST', url: '/action', payload })
}

describe('/action for non-playback clicks', () => {
  beforeEach(() => {
    clicks.length = 0
    getByRole.mockClear()
  })

  // spec: browser-control/action-is-used-for-non-playback-clicks
  it('clicks the first search-result link matched by ARIA role and name and confirms', async () => {
    const res = await postAction({ role: 'link', name: 'Desert Island Discs' })

    expect(getByRole).toHaveBeenCalledWith('link', { name: 'Desert Island Discs' })
    expect(clicks).toEqual(['link:Desert Island Discs'])
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, role: 'link', name: 'Desert Island Discs' })
  })

  // spec: browser-control/action-is-used-for-non-playback-clicks
  it('treats a name with regex metacharacters as a regular expression and clicks the first match', async () => {
    const res = await postAction({ role: 'link', name: 'Desert.*Castaway' })

    const passed = getByRole.mock.calls[0][1].name
    expect(passed).toBeInstanceOf(RegExp)
    expect((passed as RegExp).source).toBe('Desert.*Castaway')
    expect(clicks).toEqual(['link:Desert Island Discs: Castaway'])
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, role: 'link', name: 'Desert.*Castaway' })
  })

  // spec: browser-control/action-is-used-for-non-playback-clicks
  it('returns a not-found error and clicks nothing when no element matches', async () => {
    const res = await postAction({ role: 'link', name: 'Woman\'s Hour' })

    expect(res.statusCode).toBe(404)
    expect(res.json().error).toMatch(/No element with role="link" name="Woman's Hour"/)
    expect(clicks).toEqual([])
  })
})
