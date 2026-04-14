/**
 * Unit tests for vm-service HTTP endpoints.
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
}))

vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
  loginWithEnvCredentials: vi.fn(async () => {}),
  initAuthState: vi.fn(),
  getAuthState: vi.fn(() => 'authenticated'),
  isLoginPage: vi.fn(() => false),
}))

vi.mock('../../src/health.js', () => ({
  getHealth: vi.fn(() => ({
    status: 'ok',
    browser: { state: 'ready', cdpPort: 9222 },
    auth: { state: 'authenticated' },
    vpn: { state: 'unknown' },
  })),
}))

// ── Build app inline (same routes as index.ts, no listen()) ──────────────────

async function buildApp() {
  const { getPage } = await import('../../src/browser.js')
  const { handleLoginRedirect, loginWithEnvCredentials, getAuthState } = await import('../../src/auth.js')
  const { getHealth } = await import('../../src/health.js')

  const app = Fastify()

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
      return reply.status(502).send({ error: err.message })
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
      return reply.status(502).send({ error: err.message })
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

  app.get('/status', async () => {
    const health = getHealth()
    const page = await getPage()
    return { ...health, page: { url: page.url(), title: await page.title() } }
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

describe('/status', () => {
  it('returns health, browser, and auth state', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/status' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.status).toBe('ok')
    expect(body.browser.state).toBe('ready')
    expect(body.auth.state).toBe('authenticated')
    expect(body.page.url).toBe('https://www.bbc.co.uk/sounds')
  })
})
