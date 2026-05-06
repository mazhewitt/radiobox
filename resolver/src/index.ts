import 'dotenv/config'
import { randomUUID } from 'node:crypto'
import Fastify from 'fastify'
import { runWithTurnId } from './span.js'
import { launchBrowser, getPage, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { loginWithEnvCredentials, handleLoginRedirect, initAuthState, getSessionInfo } from './auth.js'
import { getServiceHealth } from './health.js'
import {
  getPlaybackState,
  playbackPlay,
  playbackPause,
  playbackStop,
  PlaybackControlNotFoundError,
  NoMediaOnPageError,
} from './playback.js'
import { searchCandidates, resolveOnDemand, ResolveNotFoundError } from './resolver.js'
import { registerResolveRoute } from './resolveRoute.js'
import { registerPlayRoute } from './playRoute.js'
import { gotoDomContentLoaded } from './navigation.js'
import { createRefresher } from './catalog/refresher.js'
import { setCatalogCache } from './mergedSearch.js'

const PORT = parseInt(process.env.PORT ?? '3000', 10)
const HOST = process.env.HOST ?? '0.0.0.0'

const BBC_SOUNDS_SEARCH = 'https://www.bbc.co.uk/sounds/search?q='

const app = Fastify({ logger: true })

app.addHook('onRequest', (req, _reply, done) => {
  const headerTurnId = req.headers['x-radiobox-turn'] as string | undefined
  const turnId = headerTurnId ?? randomUUID()
  const origin: 'inherited' | 'self' = headerTurnId ? 'inherited' : 'self'
  runWithTurnId(turnId, origin, req.log, done)
})

function browserErrorResponse(reply: any, err: unknown) {
  const recoveryMessage = maybeScheduleBrowserRecovery(err)
  if (recoveryMessage) {
    reply.raw.once('finish', () => scheduleBrowserRecoveryExit())
    return reply.status(502).send({ error: recoveryMessage })
  }

  const message = err instanceof Error ? err.message : String(err)
  return reply.status(502).send({ error: message })
}

// ── /navigate ────────────────────────────────────────────────────────────────

app.post('/navigate', {
  schema: {
    body: { type: 'object', required: ['url'], properties: { url: { type: 'string' } } },
  },
}, async (req, reply) => {
  const { url } = req.body as { url: string }
  try {
    const page = await getPage()
    const response = await gotoDomContentLoaded(page, url)
    if (!response) throw new Error('Navigation returned no response')

    await handleLoginRedirect(page, url)

    return { url: page.url(), title: await page.title(), status: response.status() }
  } catch (err: any) {
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /snapshot ─────────────────────────────────────────────────────────────────

app.post('/snapshot', {
  schema: {
    body: {
      type: 'object',
      properties: { selector: { type: 'string' } },
    },
  },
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
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /action ───────────────────────────────────────────────────────────────────

app.post('/action', {
  schema: {
    body: {
      type: 'object',
      required: ['role', 'name'],
      properties: {
        role: { type: 'string' },
        name: { type: 'string' },
      },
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
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /search ───────────────────────────────────────────────────────────────────

app.post('/search', {
  schema: {
    body: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
  },
}, async (req, reply) => {
  const { query } = req.body as { query: string }
  try {
    const page = await getPage()
    const searchUrl = BBC_SOUNDS_SEARCH + encodeURIComponent(query)
    await gotoDomContentLoaded(page, searchUrl)
    await handleLoginRedirect(page, searchUrl)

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
    req.log.error(err)
    return reply.status(502).send({ error: err.message })
  }
})

// ── /resolve ──────────────────────────────────────────────────────────────────

registerResolveRoute(app)

// ── /play, /pause, /stop, /state ──────────────────────────────────────────────
// Slice 7: resolver-owned playback via mpv child process

registerPlayRoute(app)

app.get('/resolve/on-demand', {
  schema: {
    querystring: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
  },
}, async (req, reply) => {
  const { query } = req.query as { query: string }
  try {
    const page = await getPage()
    const candidates = await searchCandidates(page, query)
    const chosen = candidates[0]
    if (!chosen) throw new ResolveNotFoundError(`No matching programme found for query: ${query}`)
    return await resolveOnDemand(page, chosen)
  } catch (err: any) {
    if (err instanceof ResolveNotFoundError) {
      return reply.status(404).send({ error: err.message })
    }
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /evaluate ─────────────────────────────────────────────────────────────────

app.post('/evaluate', {
  schema: {
    body: { type: 'object', required: ['script'], properties: { script: { type: 'string' } } },
  },
}, async (req, reply) => {
  const { script } = req.body as { script: string }
  try {
    const page = await getPage()
    const result = await page.evaluate(script)
    return { result }
  } catch (err: any) {
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /login ────────────────────────────────────────────────────────────────────

app.post('/login', async (_req, reply) => {
  try {
    await loginWithEnvCredentials()
    return { ok: true }
  } catch (err: any) {
    return reply.status(400).send({ error: err.message })
  }
})

// ── /playback ─────────────────────────────────────────────────────────────────

function playbackErrorResponse(reply: any, err: unknown) {
  if (err instanceof NoMediaOnPageError) return reply.status(409).send({ error: err.message })
  if (err instanceof PlaybackControlNotFoundError) return reply.status(404).send({ error: err.message })
  return browserErrorResponse(reply, err)
}

app.post('/playback/play', async (_req, reply) => {
  try {
    const page = await getPage()
    return await playbackPlay(page)
  } catch (err) {
    return playbackErrorResponse(reply, err)
  }
})

app.post('/playback/pause', async (_req, reply) => {
  try {
    const page = await getPage()
    return await playbackPause(page)
  } catch (err) {
    return playbackErrorResponse(reply, err)
  }
})

app.post('/playback/stop', async (_req, reply) => {
  try {
    const page = await getPage()
    return await playbackStop(page)
  } catch (err) {
    return playbackErrorResponse(reply, err)
  }
})

app.get('/playback/state', async (req, reply) => {
  try {
    const page = await getPage()
    return await getPlaybackState(page)
  } catch (err: any) {
    req.log.error(err)
    return browserErrorResponse(reply, err)
  }
})

// ── /health ───────────────────────────────────────────────────────────────────

app.get('/health', async () => {
  return getServiceHealth()
})

// ── /status ───────────────────────────────────────────────────────────────────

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
    playback = await getPlaybackState(page)
  } catch (err: any) {
    playback = { state: 'error' as const, error: err.message ?? String(err) }
  }
  return { session, page: { url: page.url(), title: await page.title() }, playback }
})

// ── startup ───────────────────────────────────────────────────────────────────

async function start() {
  // 8.6 deploy canary: no-op source change to validate image rebuild/reload path.
  initAuthState()
  await launchBrowser()

  const refresher = createRefresher({
    warn: (msg) => app.log.warn(msg),
    info: (msg) => app.log.info(msg),
  })
  await refresher.warm()
  setCatalogCache(refresher.entries())
  refresher.start()

  await app.listen({ port: PORT, host: HOST })
  app.log.info(`resolver listening on ${HOST}:${PORT}`)
}

start().catch((err) => {
  console.error(err)
  process.exit(1)
})
