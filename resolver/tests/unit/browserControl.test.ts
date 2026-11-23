/**
 * browser-control: the raw a11y-tree routes (/navigate, /snapshot, /action,
 * /evaluate) driven through the real registerBrowserRoutes handlers against a
 * stub Playwright page, and /status through the real registerStatusRoute
 * handler with the real in-memory playback state.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

// realGetPage: fall through to the real browser.getPage (no browser launched).
const state: { page: any; realGetPage: boolean } = { page: null, realGetPage: false }

vi.mock('../../src/browser.js', async (importOriginal) => {
  const original = await importOriginal<typeof import('../../src/browser.js')>()
  return {
    ...original,
    getPage: vi.fn(async () => (state.realGetPage ? original.getPage() : state.page)),
  }
})

vi.mock('../../src/auth.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/auth.js')>()),
  getSessionInfo: vi.fn(() => ({ authenticated: true, email: 'user@example.com' })),
}))

import { registerBrowserRoutes } from '../../src/browserRoutes.js'
import { registerStatusRoute } from '../../src/statusRoute.js'
import { getState, setCurrentStateInternal, transitionTo } from '../../src/playback.js'

async function build() {
  const app = Fastify()
  registerBrowserRoutes(app, { debugRoutes: true })
  registerStatusRoute(app, getState)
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
  state.realGetPage = false
  setCurrentStateInternal({ state: 'idle' })
})

function stubPage(url: string, title: string) {
  return { url: () => url, title: async () => title }
}

describe('browser-control /action', () => {
  // spec: browser-control/click-a-button-by-role-and-name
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

  // spec: browser-control/action-with-partial-name-match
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

  // spec: browser-control/action-targeting-a-non-existent-element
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
  // spec: browser-control/snapshot-a-specific-region-by-selector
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

describe('browser-control /snapshot with an invalid selector', () => {
  // spec: browser-control/snapshot-with-invalid-selector
  it('returns a 404 not-found error when the selector matches no element', async () => {
    const ariaSnapshot = vi.fn(async () => '- main')
    const locator = vi.fn((_sel: string) => ({
      count: async () => 0,
      first: () => ({ ariaSnapshot }),
    }))
    state.page = { locator }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: '#does-not-exist' } })

    expect(locator).toHaveBeenCalledWith('#does-not-exist')
    expect(res.statusCode).toBe(404)
    expect(res.json()).toEqual({ error: 'No element matches selector: #does-not-exist' })
    expect(ariaSnapshot).not.toHaveBeenCalled()
  })
})

describe('browser-control /status playback states', () => {
  // spec: browser-control/status-when-no-media-is-present
  it('reports playback.state idle with 200 when the page has no media element', async () => {
    state.page = stubPage('https://www.bbc.co.uk/sounds', 'BBC Sounds')
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(200)
    expect(res.json().playback).toEqual({ state: 'idle' })
    expect(res.json().page).toEqual({ url: 'https://www.bbc.co.uk/sounds', title: 'BBC Sounds' })
  })

  // spec: browser-control/status-during-playback-transition
  it('reports loading with mediaTime, duration and source during a playback transition', async () => {
    state.page = stubPage('https://www.bbc.co.uk/sounds', 'BBC Sounds')
    setCurrentStateInternal({ state: 'idle', mediaTime: 12.5, duration: 3600, source: 'tier2' })
    transitionTo('loading')
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(200)
    expect(res.json().playback).toMatchObject({ state: 'loading', mediaTime: 12.5, duration: 3600, source: 'tier2' })
  })

  // spec: browser-control/status-with-playback-error
  it('reports error with {code, message} and 200 when playback has failed', async () => {
    state.page = stubPage('https://www.bbc.co.uk/sounds', 'BBC Sounds')
    setCurrentStateInternal({ state: 'loading', source: 'tier1' })
    transitionTo('error', { reason: 'network', message: 'network timeout', code: 7 })
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(200)
    expect(res.json().playback.state).toBe('error')
    expect(res.json().playback.error).toEqual({ code: 7, message: 'network timeout' })
  })

  // spec: browser-control/status-when-paused
  it('reports paused with mediaTime, duration and source and 200 when paused', async () => {
    state.page = stubPage('https://www.bbc.co.uk/sounds/play/m0028y0m', 'Desert Island Discs')
    setCurrentStateInternal({ state: 'idle', mediaTime: 45.0, duration: 3600.0, source: 'tier3' })
    transitionTo('paused')
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(200)
    expect(res.json().playback).toMatchObject({ state: 'paused', mediaTime: 45.0, duration: 3600.0, source: 'tier3' })
  })

  // spec: browser-control/status-when-browser-is-unavailable
  it('returns 503 with an error field when the browser is not yet initialized', async () => {
    state.realGetPage = true
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(503)
    expect(res.json()).toEqual({ error: 'Browser is not initialized' })
  })
})

describe('browser-control /evaluate', () => {
  // spec: browser-control/execute-a-script-that-throws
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

describe('browser-control /navigate', () => {
  // spec: browser-control/navigate-to-a-valid-bbc-sounds-url
  it('navigates the browser to the posted BBC Sounds URL and returns the final URL after redirects and the page title', async () => {
    const requested = 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm'
    const redirected = 'https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm'
    let current = 'about:blank'
    const goto = vi.fn(async (url: string) => {
      current = url === requested ? redirected : url
      return { status: () => 200 }
    })
    state.page = {
      goto,
      url: () => current,
      title: async () => (current === redirected ? 'BBC Radio 4 - BBC Sounds' : ''),
      locator: () => ({ ariaSnapshot: async () => '- main:\n  - heading "BBC Radio 4"' }),
      waitForTimeout: async () => {},
    }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/navigate', payload: { url: requested } })

    expect(goto).toHaveBeenCalledWith(requested, { waitUntil: 'domcontentloaded' })
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ url: redirected, title: 'BBC Radio 4 - BBC Sounds', status: 200 })
  })
})

describe('browser-control /snapshot of the full page', () => {
  function bodyPage() {
    const bodyYaml = '- banner:\n  - link "BBC Sounds"\n- main:\n  - heading "Radio 4" [level=1]'
    const locator = vi.fn((sel: string) => ({
      count: async () => (sel === 'body' ? 1 : 0),
      first: () => ({ ariaSnapshot: async () => (sel === 'body' ? bodyYaml : '') }),
    }))
    return { locator, bodyYaml }
  }

  // spec: browser-control/snapshot-the-full-page
  it('snapshots the full page body when no selector is posted', async () => {
    const { locator, bodyYaml } = bodyPage()
    state.page = { locator }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: {} })

    expect(locator).toHaveBeenCalledWith('body')
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ selector: 'body', snapshot: bodyYaml })
  })

  // spec: browser-control/snapshot-the-full-page
  it('snapshots the full page body when selector "body" is posted', async () => {
    const { locator, bodyYaml } = bodyPage()
    state.page = { locator }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: 'body' } })

    expect(locator).toHaveBeenCalledWith('body')
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ selector: 'body', snapshot: bodyYaml })
  })
})

describe('browser-control /evaluate returning a value', () => {
  // spec: browser-control/execute-a-script-that-returns-a-value
  it('evaluates the posted script in the page context and returns its result as JSON', async () => {
    const evaluate = vi.fn(async (script: string) => (script === 'document.title' ? 'BBC Sounds - Music. Radio. Podcasts' : undefined))
    state.page = { evaluate }
    const app = await build()

    const res = await app.inject({ method: 'POST', url: '/evaluate', payload: { script: 'document.title' } })

    expect(evaluate).toHaveBeenCalledWith('document.title')
    expect(res.statusCode).toBe(200)
    expect(res.headers['content-type']).toMatch(/application\/json/)
    expect(res.json()).toEqual({ result: 'BBC Sounds - Music. Radio. Podcasts' })
  })
})

describe('browser-control /status with an unauthenticated session', () => {
  // spec: browser-control/status-with-unauthenticated-session
  it('reports session {authenticated:false, email:null} with page and playback and 200', async () => {
    const auth = await import('../../src/auth.js')
    const realAuth = await vi.importActual<typeof import('../../src/auth.js')>('../../src/auth.js')
    // No BBC ID session: the real auth state has never been set to authenticated.
    expect(realAuth.getAuthState()).not.toBe('authenticated')
    vi.mocked(auth.getSessionInfo).mockImplementationOnce(realAuth.getSessionInfo)
    state.page = stubPage('https://www.bbc.co.uk/sounds', 'BBC Sounds')
    const app = await build()

    const res = await app.inject({ method: 'GET', url: '/status' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({
      session: { authenticated: false, email: null },
      page: { url: 'https://www.bbc.co.uk/sounds', title: 'BBC Sounds' },
      playback: { state: 'idle' },
    })
  })
})
