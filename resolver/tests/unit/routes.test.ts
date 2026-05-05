/**
 * Unit tests for resolver HTTP endpoints.
 * Uses Fastify's inject() — no real browser, no network.
 * Playwright calls are mocked at the module level.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import Fastify from 'fastify'

// ── Mocks ─────────────────────────────────────────────────────────────────────

const mockPage = {
  url: vi.fn(() => 'https://www.bbc.co.uk/sounds'),
  title: vi.fn(async () => 'BBC Sounds'),
  goto: vi.fn(async () => ({ status: () => 200 })),
  locator: vi.fn(() => ({
    count: vi.fn(async () => 1),
    first: vi.fn(() => ({ ariaSnapshot: vi.fn(async () => '- heading "BBC Sounds"') })),
  })),
  getByRole: vi.fn(() => ({
    count: vi.fn(async () => 1),
    first: vi.fn(() => ({ click: vi.fn(async () => {}) })),
  })),
  evaluate: vi.fn(async (script: string) => script === 'document.title' ? 'BBC Sounds' : null),
  waitForSelector: vi.fn(async () => {}),
  waitForURL: vi.fn(async () => {}),
}

vi.mock('../../src/browser.js', () => ({
  getPage: vi.fn(async () => mockPage),
  getBrowserStatus: vi.fn(() => ({ state: 'ready', cdpPort: 9222 })),
  launchBrowser: vi.fn(async () => {}),
  getContext: vi.fn(async () => ({})),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

vi.mock('../../src/navigation.js', () => ({
  gotoDomContentLoaded: vi.fn(async () => ({ status: () => 200 })),
}))

vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
  loginWithEnvCredentials: vi.fn(async () => {}),
  initAuthState: vi.fn(),
  getAuthState: vi.fn(() => 'authenticated'),
  getSessionInfo: vi.fn(() => ({ authenticated: true, email: 'user@example.com' })),
  isLoginPage: vi.fn(() => false),
}))

vi.mock('../../src/health.js', () => ({
  getServiceHealth: vi.fn(async () => ({
    vpn: { connected: true, detected_country: 'GB', last_check: '2026-04-19T10:30:00Z' },
    browser: { running: true },
  })),
}))

class MockPlaybackControlNotFoundError extends Error {
  constructor(verb: string) { super(`playback control not found for verb: ${verb}`); this.name = 'PlaybackControlNotFoundError' }
}
class MockNoMediaOnPageError extends Error {
  constructor() { super('no media element present on the current page'); this.name = 'NoMediaOnPageError' }
}

vi.mock('../../src/playback.js', () => ({
  getPlaybackState: vi.fn(async () => ({ state: 'idle' })),
  playbackPlay: vi.fn(async () => ({ state: 'playing', mediaTime: 0, duration: null, source: 'https://x/y' })),
  playbackPause: vi.fn(async () => ({ state: 'paused', mediaTime: 42, duration: 120, source: 'https://x/y' })),
  playbackStop: vi.fn(async () => ({ state: 'stopped', mediaTime: 0, duration: 120, source: 'https://x/y' })),
  PlaybackControlNotFoundError: MockPlaybackControlNotFoundError,
  NoMediaOnPageError: MockNoMediaOnPageError,
}))

class MockResolveNotFoundError extends Error {
  constructor(message: string) { super(message); this.name = 'ResolveNotFoundError' }
}

vi.mock('../../src/resolver.js', () => ({
  searchCandidates: vi.fn(async () => ([{
    programme_id: 'm0028y0m',
    title: 'Desert Island Discs',
    href: '/sounds/play/m0028y0m',
  }])),
  resolveOnDemand: vi.fn(async () => ({
    title: 'Desert Island Discs',
    id: 'm0028y0m',
    vpid: 'b01b8xkp',
    url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
  })),
  ResolveNotFoundError: MockResolveNotFoundError,
}))

beforeEach(() => {
  vi.clearAllMocks()
})

// ── Build app inline (same routes as index.ts, no listen()) ──────────────────

async function buildApp() {
  const { getPage, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } = await import('../../src/browser.js')
  const { handleLoginRedirect, loginWithEnvCredentials, getSessionInfo } = await import('../../src/auth.js')
  const { getServiceHealth } = await import('../../src/health.js')
  const { searchCandidates, resolveOnDemand, ResolveNotFoundError } = await import('../../src/resolver.js')
  const {
    getPlaybackState,
    playbackPlay,
    playbackPause,
    playbackStop,
    PlaybackControlNotFoundError,
    NoMediaOnPageError,
  } = await import('../../src/playback.js')

  const app = Fastify()

  function browserFailureResponse(reply: any, err: unknown) {
    const recoveryMessage = maybeScheduleBrowserRecovery(err)
    if (recoveryMessage) {
      reply.raw.once('finish', () => scheduleBrowserRecoveryExit())
      return reply.status(502).send({ error: recoveryMessage })
    }
    const message = err instanceof Error ? err.message : String(err)
    return reply.status(502).send({ error: message })
  }

  app.post('/navigate', {
    schema: { body: { type: 'object', required: ['url'], properties: { url: { type: 'string' } } } },
  }, async (req, reply) => {
    const { url } = req.body as { url: string }
    try {
      const page = await getPage()
      const response = await page.goto(url, { waitUntil: 'domcontentloaded' })
      if (!response) throw new Error('Navigation returned no response')
      await handleLoginRedirect(page as any, url)
      return { url: page.url(), title: await page.title(), status: response.status() }
    } catch (err: any) {
      return browserFailureResponse(reply, err)
    }
  })

  app.post('/snapshot', {
    schema: { body: { type: 'object', properties: { selector: { type: 'string' } } } },
  }, async (req, reply) => {
    const { selector = 'body' } = (req.body as { selector?: string }) ?? {}
    try {
      const page = await getPage()
      const locator = page.locator(selector)
      const count = await locator.count()
      if (count === 0) return reply.status(404).send({ error: `No element matches selector: ${selector}` })
      const yaml = await locator.first().ariaSnapshot()
      return { selector, snapshot: yaml }
    } catch (err: any) {
      return browserFailureResponse(reply, err)
    }
  })

  app.post('/action', {
    schema: {
      body: {
        type: 'object', required: ['role', 'name'],
        properties: { role: { type: 'string' }, name: { type: 'string' } },
      },
    },
  }, async (req, reply) => {
    const { role, name } = req.body as { role: string; name: string }
    try {
      const page = await getPage()
        // Support regex: /pattern/flags syntax or auto-detect metacharacters
        const regexMatch = name.match(/^\/(.+)\/([gimsuy]*)$/)
        const nameMatch = regexMatch
          ? new RegExp(regexMatch[1], regexMatch[2])
          : /[.*+?^${}()|[\]\\]/.test(name) ? new RegExp(name) : name
      const locator = page.getByRole(role as any, { name: nameMatch })
      const count = await locator.count()
      if (count === 0) return reply.status(404).send({ error: `No element with role="${role}" name="${name}"` })
      await locator.first().click()
      return { ok: true, role, name }
    } catch (err: any) {
      return browserFailureResponse(reply, err)
    }
  })

  app.get('/resolve/on-demand', {
    schema: {
      querystring: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
    },
  }, async (req, reply) => {
    const { query } = req.query as { query: string }
    try {
      const page = await getPage()
      const candidates = await searchCandidates(page as any, query)
      const chosen = candidates[0]
      if (!chosen) throw new ResolveNotFoundError(`No matching programme found for query: ${query}`)
      return await resolveOnDemand(page as any, chosen)
    } catch (err: any) {
      if (err instanceof ResolveNotFoundError) {
        return reply.status(404).send({ error: err.message })
      }
      return browserFailureResponse(reply, err)
    }
  })

  app.post('/search', {
    schema: {
      body: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
    },
  }, async (req, reply) => {
    const { query } = req.body as { query: string }
    try {
      const { gotoDomContentLoaded } = await import('../../src/navigation.js')
      const page = await getPage()
      const searchUrl = `https://www.bbc.co.uk/sounds/search?q=${encodeURIComponent(query)}`
      await gotoDomContentLoaded(page as any, searchUrl)
      await handleLoginRedirect(page as any, searchUrl)

      // Prefer specific results region, then main, then body
      const resultsLocator = page.locator('[data-testid="search-results"], [role="list"]')
      const resultsCount = await resultsLocator.count()
      let snapshot: string
      if (resultsCount > 0) {
        snapshot = await resultsLocator.first().ariaSnapshot()
      } else {
        const mainLocator = page.locator('main')
        snapshot = (await mainLocator.count()) > 0
          ? await mainLocator.first().ariaSnapshot()
          : await page.locator('body').ariaSnapshot()
      }
      return { query, url: page.url(), snapshot }
    } catch (err: any) {
      return reply.status(502).send({ error: err.message })
    }
  })

  app.post('/login', async (_req, reply) => {
    try {
      await loginWithEnvCredentials()
      return { ok: true }
    } catch (err: any) {
      return reply.status(400).send({ error: err.message })
    }
  })

  function playbackErrorResponse(reply: any, err: unknown) {
    if (err instanceof NoMediaOnPageError) return reply.status(409).send({ error: (err as Error).message })
    if (err instanceof PlaybackControlNotFoundError) return reply.status(404).send({ error: (err as Error).message })
    return browserFailureResponse(reply, err)
  }

  app.post('/playback/play', async (_req, reply) => {
    try { const page = await getPage(); return await playbackPlay(page as any) }
    catch (err) { return playbackErrorResponse(reply, err) }
  })
  app.post('/playback/pause', async (_req, reply) => {
    try { const page = await getPage(); return await playbackPause(page as any) }
    catch (err) { return playbackErrorResponse(reply, err) }
  })
  app.post('/playback/stop', async (_req, reply) => {
    try { const page = await getPage(); return await playbackStop(page as any) }
    catch (err) { return playbackErrorResponse(reply, err) }
  })
  app.get('/playback/state', async (_req, reply) => {
    try { const page = await getPage(); return await getPlaybackState(page as any) }
    catch (err: any) { return browserFailureResponse(reply, err) }
  })

  app.get('/health', async () => {
    return getServiceHealth()
  })

  app.get('/status', async (_req, reply) => {
    const session = getSessionInfo()
    let page
    try {
      page = await getPage()
    } catch (err: any) {
      return reply.status(503).send({ error: err.message ?? 'browser unavailable' })
    }
    let playback
    try {
      playback = await getPlaybackState(page as any)
    } catch (err: any) {
      playback = { state: 'error' as const, error: err.message ?? String(err) }
    }
    return { session, page: { url: page.url(), title: await page.title() }, playback }
  })

  await app.ready()
  return app
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe('/navigate', () => {
  it('returns url and title on success', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/navigate', payload: { url: 'https://www.bbc.co.uk/sounds' } })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.url).toBe('https://www.bbc.co.uk/sounds')
    expect(body.title).toBe('BBC Sounds')
  })

  it('returns 400 when url is missing', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/navigate', payload: {} })
    expect(res.statusCode).toBe(400)
  })
})

describe('/snapshot', () => {
  it('returns yaml snapshot for a valid selector', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: 'main' } })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.snapshot).toContain('heading')
  })

  it('returns 404 when selector matches nothing', async () => {
    const { getPage } = await import('../../src/browser.js')
    vi.mocked(getPage).mockResolvedValueOnce({
      ...mockPage,
      locator: vi.fn(() => ({ count: vi.fn(async () => 0), first: vi.fn() })),
    } as any)
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/snapshot', payload: { selector: '.nonexistent' } })
    expect(res.statusCode).toBe(404)
  })
})

describe('/action', () => {
  it('clicks element by role and name', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button', name: 'Play' } })
    expect(res.statusCode).toBe(200)
    expect(res.json().ok).toBe(true)
  })

  it('returns 404 when element not found', async () => {
    const { getPage } = await import('../../src/browser.js')
    vi.mocked(getPage).mockResolvedValueOnce({
      ...mockPage,
      getByRole: vi.fn(() => ({ count: vi.fn(async () => 0), first: vi.fn() })),
    } as any)
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button', name: 'Nonexistent' } })
    expect(res.statusCode).toBe(404)
  })

  it('returns 400 when body is missing required fields', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/action', payload: { role: 'button' } })
    expect(res.statusCode).toBe(400)
  })
})

describe('/resolve/on-demand', () => {
  it('returns programme metadata including explicit vpid on success', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/resolve/on-demand?query=desert%20island%20discs' })
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({
      title: 'Desert Island Discs',
      id: 'm0028y0m',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    })
  })

  it('returns 404 when resolver finds no matching programme', async () => {
    const { resolveOnDemand, ResolveNotFoundError } = await import('../../src/resolver.js')
    vi.mocked(resolveOnDemand).mockRejectedValueOnce(new ResolveNotFoundError('No matching programme found for query: zzz'))
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/resolve/on-demand?query=zzz' })
    expect(res.statusCode).toBe(404)
    expect(res.json().error).toMatch(/no matching programme/i)
  })

  it('returns 502 when browser or resolver infrastructure is unavailable', async () => {
    const { getPage } = await import('../../src/browser.js')
    vi.mocked(getPage).mockRejectedValueOnce(new Error('browser unavailable'))
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/resolve/on-demand?query=desert%20island%20discs' })
    expect(res.statusCode).toBe(502)
    expect(res.json().error).toMatch(/browser unavailable/i)
  })

  it('returns 400 when query is missing', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/resolve/on-demand' })
    expect(res.statusCode).toBe(400)
  })

  it('returns a clear restart error when browser recovery is triggered', async () => {
    const { resolveOnDemand } = await import('../../src/resolver.js')
    const { maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } = await import('../../src/browser.js')
    vi.mocked(resolveOnDemand).mockRejectedValueOnce(new Error('page.goto: net::ERR_TOO_MANY_REDIRECTS at https://www.bbc.co.uk/sounds/play/m002vm56'))
    vi.mocked(maybeScheduleBrowserRecovery).mockReturnValueOnce('Browser session lost during BBC recovery; restarting resolver')

    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/resolve/on-demand?query=desert%20island%20discs' })

    expect(res.statusCode).toBe(502)
    expect(res.json().error).toBe('Browser session lost during BBC recovery; restarting resolver')
    expect(scheduleBrowserRecoveryExit).toHaveBeenCalled()
  })
})

describe('/login', () => {
  it('returns ok on successful login', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/login' })
    expect(res.statusCode).toBe(200)
    expect(res.json().ok).toBe(true)
  })

  it('returns 400 when credentials are not configured', async () => {
    const { loginWithEnvCredentials } = await import('../../src/auth.js')
    vi.mocked(loginWithEnvCredentials).mockRejectedValueOnce(new Error('BBC_ID_EMAIL and BBC_ID_PASSWORD must be set'))
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/login' })
    expect(res.statusCode).toBe(400)
    expect(res.json().error).toContain('BBC_ID_EMAIL')
  })
})

describe('/health', () => {
  it('returns VPN and browser readiness', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/health' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.vpn.connected).toBe(true)
    expect(body.vpn.detected_country).toBe('GB')
    expect(body.browser.running).toBe(true)
    expect(body.browser.binary).toBeUndefined()
  })

  it('surfaces browser.running=false with a diagnostic reason', async () => {
    const { getServiceHealth } = await import('../../src/health.js')
    vi.mocked(getServiceHealth).mockResolvedValueOnce({
      vpn: { connected: true, detected_country: 'GB', last_check: '2026-04-19T10:30:00Z' },
      browser: { running: false, reason: 'Browser process disconnected unexpectedly' },
    })
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/health' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.browser.running).toBe(false)
    expect(body.browser.reason).toMatch(/disconnected/)
  })

  it('surfaces vpn.reason when the VPN check times out', async () => {
    const { getServiceHealth } = await import('../../src/health.js')
    vi.mocked(getServiceHealth).mockResolvedValueOnce({
      vpn: { connected: false, detected_country: null, last_check: '2026-04-19T10:30:00Z', reason: 'check_timeout' },
      browser: { running: true },
    })
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/health' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.vpn.connected).toBe(false)
    expect(body.vpn.reason).toBe('check_timeout')
  })
})

describe('/status', () => {
  it('returns session, page, and playback state', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.session.authenticated).toBe(true)
    expect(body.session.email).toBe('user@example.com')
    expect(body.page.url).toBe('https://www.bbc.co.uk/sounds')
    expect(body.page.title).toBe('BBC Sounds')
  })

  it('includes a playback field derived from getPlaybackState', async () => {
    const { getPlaybackState } = await import('../../src/playback.js')
    vi.mocked(getPlaybackState).mockResolvedValueOnce({ state: 'playing', mediaTime: 5, duration: 600, source: 'https://x' })
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(200)
    expect(res.json().playback).toEqual({ state: 'playing', mediaTime: 5, duration: 600, source: 'https://x' })
  })

  it('surfaces playback-probe errors as state=error (no silent idle)', async () => {
    const { getPlaybackState } = await import('../../src/playback.js')
    vi.mocked(getPlaybackState).mockRejectedValueOnce(new Error('probe failed'))
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.playback.state).toBe('error')
    expect(body.playback.error).toMatch(/probe failed/)
  })

  it('returns 503 when the browser is unavailable', async () => {
    const { getPage } = await import('../../src/browser.js')
    vi.mocked(getPage).mockRejectedValueOnce(new Error('Browser crashed; service restart in progress'))
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(503)
    expect(res.json().error).toMatch(/Browser crashed/)
  })

  it('returns unauthenticated session when not logged in', async () => {
    const { getSessionInfo } = await import('../../src/auth.js')
    vi.mocked(getSessionInfo).mockReturnValueOnce({ authenticated: false, email: null })
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.session.authenticated).toBe(false)
    expect(body.session.email).toBeNull()
  })
})

describe('/playback/play', () => {
  it('returns the resulting playback state on success', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/play' })
    expect(res.statusCode).toBe(200)
    expect(res.json().state).toBe('playing')
  })

  it('maps PlaybackControlNotFoundError to 404', async () => {
    const { playbackPlay } = await import('../../src/playback.js')
    vi.mocked(playbackPlay).mockRejectedValueOnce(new MockPlaybackControlNotFoundError('play'))
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/play' })
    expect(res.statusCode).toBe(404)
    expect(res.json().error).toMatch(/playback control not found/)
  })
})

describe('/playback/pause', () => {
  it('returns paused state', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/pause' })
    expect(res.statusCode).toBe(200)
    expect(res.json().state).toBe('paused')
  })

  it('maps NoMediaOnPageError to 409', async () => {
    const { playbackPause } = await import('../../src/playback.js')
    vi.mocked(playbackPause).mockRejectedValueOnce(new MockNoMediaOnPageError())
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/pause' })
    expect(res.statusCode).toBe(409)
  })
})

describe('/playback/stop', () => {
  it('returns stopped state', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/stop' })
    expect(res.statusCode).toBe(200)
    expect(res.json().state).toBe('stopped')
  })

  it('maps PlaybackControlNotFoundError to 404', async () => {
    const { playbackStop } = await import('../../src/playback.js')
    vi.mocked(playbackStop).mockRejectedValueOnce(new MockPlaybackControlNotFoundError('pause'))
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/playback/stop' })
    expect(res.statusCode).toBe(404)
  })
})

describe('/playback/state', () => {
  it('returns the canonical state shape', async () => {
    const { getPlaybackState } = await import('../../src/playback.js')
    vi.mocked(getPlaybackState).mockResolvedValueOnce({ state: 'loading', mediaTime: 0, duration: null })
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/playback/state' })
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ state: 'loading', mediaTime: 0, duration: null })
  })

  it.each(['playing', 'paused', 'stopped', 'loading', 'error', 'idle'] as const)(
    'accepts canonical state value %s',
    async (state) => {
      const { getPlaybackState } = await import('../../src/playback.js')
      vi.mocked(getPlaybackState).mockResolvedValueOnce({ state })
      const app = await buildApp()
      const res = await app.inject({ method: 'GET', url: '/playback/state' })
      expect(res.statusCode).toBe(200)
      expect(res.json().state).toBe(state)
    },
  )
})

describe('POST /search', () => {
  it('navigates to the search URL with encoded query', async () => {
    const { gotoDomContentLoaded } = await import('../../src/navigation.js')
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'desert island discs' } })
    expect(res.statusCode).toBe(200)
    expect(gotoDomContentLoaded).toHaveBeenCalledWith(
      expect.anything(),
      'https://www.bbc.co.uk/sounds/search?q=desert%20island%20discs',
    )
    expect(res.json().query).toBe('desert island discs')
  })

  it('returns snapshot from [data-testid="search-results"] when present', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'test' } })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.url).toBe('https://www.bbc.co.uk/sounds')
    expect(body.snapshot).toContain('heading')
  })

  it('falls back to [role="list"] when data-testid returns 0 results', async () => {
    const { getPage } = await import('../../src/browser.js')
    // First locator call (data-testid+role=list) returns 0, second (role=list) returns 1
    let callCount = 0
    vi.mocked(getPage).mockResolvedValueOnce({
      ...mockPage,
      url: vi.fn(() => 'https://www.bbc.co.uk/sounds/search?q=test'),
      locator: vi.fn(() => {
        callCount++
        // data-testid=search-results, [role=list] -> count 0 (first call for the combined selector)
        // then the fallback main checks
        if (callCount === 1) {
          return { count: vi.fn(async () => 0), first: vi.fn(() => ({ ariaSnapshot: vi.fn(async () => '') })) }
        }
        // main locator
        return { count: vi.fn(async () => 1), first: vi.fn(() => ({ ariaSnapshot: vi.fn(async () => '- list\n  - listitem "Desert Island Discs"') })) }
      }),
    } as any)
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'test' } })
    expect(res.statusCode).toBe(200)
    expect(res.json().snapshot).toContain('Desert Island Discs')
  })

  it('falls back to body when no search containers or main exist', async () => {
    const { getPage } = await import('../../src/browser.js')
    // All selectors return 0 except body; body uses .ariaSnapshot() directly (not .first())
    let callCount = 0
    vi.mocked(getPage).mockResolvedValueOnce({
      ...mockPage,
      url: vi.fn(() => 'https://www.bbc.co.uk/sounds/search?q=test'),
      locator: vi.fn(() => {
        callCount++
        const isBody = callCount === 3 // 1=results, 2=main, 3=body
        return {
          count: vi.fn(async () => isBody ? 1 : 0),
          first: vi.fn(() => ({ ariaSnapshot: vi.fn(async () => '- body') })),
          ariaSnapshot: vi.fn(async () => '- body'),
        }
      }),
    } as any)
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'test' } })
    expect(res.statusCode).toBe(200)
    expect(res.json().snapshot).toContain('body')
  })

  it('calls handleLoginRedirect after navigation', async () => {
    const { handleLoginRedirect } = await import('../../src/auth.js')
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'desert island discs' } })
    expect(res.statusCode).toBe(200)
    expect(handleLoginRedirect).toHaveBeenCalledWith(
      expect.anything(),
      'https://www.bbc.co.uk/sounds/search?q=desert%20island%20discs',
    )
  })

  it('returns 400 when query is missing', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: {} })
    expect(res.statusCode).toBe(400)
  })

  it('returns 502 when navigation fails', async () => {
    const { gotoDomContentLoaded } = await import('../../src/navigation.js')
    vi.mocked(gotoDomContentLoaded).mockRejectedValueOnce(new Error('page.goto: net::ERR_NAME_NOT_RESOLVED'))
    const app = await buildApp()
    const res = await app.inject({ method: 'POST', url: '/search', payload: { query: 'test' } })
    expect(res.statusCode).toBe(502)
    expect(res.json().error).toMatch(/ERR_NAME_NOT_RESOLVED/)
  })
})
