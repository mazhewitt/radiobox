/**
 * browser-control: the raw a11y-tree routes (/navigate, /snapshot, /action,
 * /evaluate) driven through the real registerBrowserRoutes handlers against a
 * stub Playwright page.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

const state: { page: any } = { page: null }

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage: vi.fn(async () => state.page),
}))

import { registerBrowserRoutes } from '../../src/browserRoutes.js'

async function build() {
  const app = Fastify()
  registerBrowserRoutes(app, { debugRoutes: true })
  await app.ready()
  return app
}

function roleLocator(count: number) {
  const click = vi.fn(async () => {})
  const first = vi.fn(() => ({ click }))
  return { locator: { count: vi.fn(async () => count), first }, click, first }
}

beforeEach(() => {
  state.page = null
})

describe('browser-control /action', () => {
  it('clicks the element matching role and name and confirms the action', async () => {
    const { locator, click } = roleLocator(2)
    const getByRole = vi.fn(() => locator)
    state.page = { getByRole }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button', name: 'Play' } })

    expect(getByRole).toHaveBeenCalledWith('button', { name: 'Play' })
    expect(click).toHaveBeenCalledTimes(1)
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, role: 'button', name: 'Play' })
  })

  it('treats a name with regex metacharacters as a regular expression and clicks the first match', async () => {
    const { locator, click, first } = roleLocator(3)
    const getByRole = vi.fn(() => locator)
    state.page = { getByRole }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button', name: 'Play.*Radio 4' } })

    expect(res.statusCode).toBe(200)
    const nameArg = (getByRole.mock.calls[0] as any[])[1].name
    expect(nameArg).toBeInstanceOf(RegExp)
    expect((nameArg as RegExp).source).toBe('Play.*Radio 4')
    expect((nameArg as RegExp).test('Play Today on Radio 4')).toBe(true)
    expect(first).toHaveBeenCalledTimes(1)
    expect(click).toHaveBeenCalledTimes(1)
  })

  it('returns a not-found error and performs no click when no element matches', async () => {
    const { locator, click, first } = roleLocator(0)
    state.page = { getByRole: vi.fn(() => locator) }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button', name: 'Nope' } })

    expect(res.statusCode).toBe(404)
    expect(res.json().error).toMatch(/No element with role="button" name="Nope"/)
    expect(first).not.toHaveBeenCalled()
    expect(click).not.toHaveBeenCalled()
  })
})

describe('browser-control /snapshot', () => {
  it('returns only the ARIA snapshot (YAML) of the element matching the selector, never the full page', async () => {
    const regionYaml = '- main:\n  - heading "Radio 4" [level=1]'
    // The full page carries far more than the region (navigation, footer, ...).
    const fullPageYaml = [
      '- banner:',
      ...Array.from({ length: 200 }, (_, i) => `  - link "Nav item ${i}"`),
      regionYaml,
      '- contentinfo:',
      ...Array.from({ length: 200 }, (_, i) => `  - link "Footer item ${i}"`),
    ].join('\n')
    const snapshots: Record<string, string> = { main: regionYaml, body: fullPageYaml }
    const locator = vi.fn((sel: string) => ({
      count: async () => (sel in snapshots ? 1 : 0),
      first: () => ({ ariaSnapshot: async () => snapshots[sel] }),
      ariaSnapshot: async () => snapshots[sel],
    }))
    state.page = { locator }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: 'main' } })

    expect(res.statusCode).toBe(200)
    expect(locator).toHaveBeenCalledWith('main')
    expect(locator).not.toHaveBeenCalledWith('body')
    // Exactly the region's YAML and nothing else: no full-page content, no extra fields.
    expect(res.json()).toEqual({ selector: 'main', snapshot: regionYaml })
    expect(res.json().snapshot).not.toContain('Nav item')
    expect(res.json().snapshot).not.toContain('Footer item')
    expect(res.body.length).toBeLessThan(fullPageYaml.length / 10)
  })
})

describe('browser-control /evaluate', () => {
  it('returns an error response carrying the exception message when the script throws', async () => {
    const evaluate = vi.fn(async () => {
      throw new Error('page.evaluate: Error: boom from script')
    })
    state.page = { evaluate }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/evaluate', payload: { script: 'throw new Error("boom from script")' } })

    expect(evaluate).toHaveBeenCalledWith('throw new Error("boom from script")')
    expect(res.statusCode).toBe(502)
    expect(res.json().error).toContain('boom from script')
  })
})
