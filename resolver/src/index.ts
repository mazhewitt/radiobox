import 'dotenv/config'
import { randomUUID } from 'node:crypto'
import Fastify from 'fastify'
import { runWithTurnId } from './span.js'
import { launchBrowser, getPage, getBrowserStatus, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } from './browser.js'
import { loginWithEnvCredentials, handleLoginRedirect, initAuthState, getSessionInfo } from './auth.js'
import { getServiceHealth } from './health.js'
import { getState } from './playback.js'
import { reroutePlaybackBody } from './spawnPlayback.js'
import { searchCandidates, resolveOnDemand, ResolveNotFoundError } from './resolver/vpidExtraction.js'
import { registerResolveRoute } from './resolveRoute.js'
import { registerPlayRoute } from './playRoute.js'
import { gotoDomContentLoaded } from './navigation.js'
import { createRefresher } from './catalog/refresher.js'
import { ProgrammesIndexRefresher } from './catalog/programmesCrawler.js'
import { setCatalogCache, setProgrammesIndex } from './mergedSearch.js'
import { registerCatalogMatchRoute } from './catalogMatchRoute.js'
import { registerProgrammesRoute } from './programmesRoute.js'
import { EpisodeMemory } from './episodeMemory.js'
import { createResolver } from './resolver/index.js'
import { resolveStationId } from './catalog.js'
import { getVpnReadiness, startVpnReadinessLog } from './vpn.js'
import { getCookieHeader } from './cookieJar.js'
import { buildShimManifest } from './liveShim.js'
import { initZoneState, createPipeWireController, startLivingRoomMonitor } from './zone.js'
import { attachEpisodeMemory } from './episodeMemoryHooks.js'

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

// ── Resolver (T1→T2→T3 cascade) ───────────────────────────────────────────────

const resolver = createResolver({
  getPage,
  getBrowserStatus: () => {
    const s = getBrowserStatus()
    return { state: s.state, lastError: s.lastError }
  },
  resolveStationId,
  getVpnReadiness,
  getCookieHeader,
  log: { info: (obj, msg) => app.log.info(obj, msg) },
})

// ── /resolve ──────────────────────────────────────────────────────────────────

registerResolveRoute(app, { resolver })

// ── /play, /pause, /stop, /state ──────────────────────────────────────────────
// Slice 7: resolver-owned playback via mpv child process

registerPlayRoute(app, { resolver })

// ── /catalog/match ────────────────────────────────────────────────────────────

registerCatalogMatchRoute(app)

// ── /programmes/:programme_id/episodes ────────────────────────────────────────

const episodeMemory = EpisodeMemory.fromEnv(app.log)
episodeMemory.load()
registerProgrammesRoute(app, { memory: episodeMemory })
// The same instance the listing reads from: the playback observers write it
// back on eof/pause/stop/next play via episodeMemoryHooks. Two instances over
// one file would clobber each other's records.
attachEpisodeMemory(episodeMemory)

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
  const playback = getState()
  return { session, page: { url: page.url(), title: await page.title() }, playback }
})

// ── /live-shim/:stationId.m3u8 ───────────────────────────────────────────────
// Loopback-only endpoint. Returns a VOD-shaped rewrite of BBC's .rewind.m3u8
// so that mpv can seek through ~6 h of broadcast history.
// Loopback guard limits callers to the resolver-network namespace (mpv in
// this container, plus any sibling container joined via `container:` netns —
// notably the chromium browser). External hosts cannot reach this URL.
// Fastify trustProxy is unset, so req.ip resolves to the socket peer and
// cannot be spoofed via X-Forwarded-For.

// All current catalog station IDs match this regex (underscores + lowercase
// only; see resolver/src/catalog.ts). Extend to include hyphens if a future
// BBC station ID introduces one.
const STATION_ID_RE = /^[a-z0-9_]+$/

app.get('/live-shim/:stationId.m3u8', async (req, reply) => {
  const ip = req.ip
  if (ip !== '127.0.0.1' && ip !== '::1' && ip !== '::ffff:127.0.0.1') {
    return reply.status(403).send({ error: 'forbidden' })
  }

  const { stationId } = req.params as { stationId: string }
  if (!STATION_ID_RE.test(stationId)) {
    return reply.status(404).send({ error: 'not found' })
  }

  try {
    const manifest = await buildShimManifest(stationId)
    return reply
      .status(200)
      .header('Content-Type', 'application/vnd.apple.mpegurl')
      .send(manifest)
  } catch (err: any) {
    req.log.error(err)
    return reply.status(502).send({ error: err instanceof Error ? err.message : String(err) })
  }
})

// ── startup ───────────────────────────────────────────────────────────────────

async function start() {
  initAuthState()
  await launchBrowser()

  const refresher = createRefresher({
    warn: (msg) => app.log.warn(msg),
    info: (msg) => app.log.info(msg),
  })
  await refresher.warm()
  setCatalogCache(refresher.entries())
  refresher.start()

  // The supplementary /programmes A-Z index, alongside — never merged into —
  // the directory catalog above. `warm()` is snapshot-ONLY and never fetches,
  // which is exactly why it is safe to await here: `start()` then kicks the
  // ~523-request crawl off in the background. `entries()` hands out the live,
  // in-place-mutated map, so this one call stays current across refreshes.
  const programmesRefresher = new ProgrammesIndexRefresher({
    warn: (msg) => app.log.warn(msg),
    info: (msg) => app.log.info(msg),
  })
  await programmesRefresher.warm()
  setProgrammesIndex(programmesRefresher.entries())
  programmesRefresher.start()

  // Steady-state VPN readiness line, one per interval
  // (RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS, 0 disables). Without it a
  // BBC-blocked exit is only observable on a turn someone spoke — see
  // .scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md and the
  // vpn-geo-blocked.yml alert rule that consumes these lines.
  startVpnReadinessLog(app.log)

  // Speaker-zone state (pipewire-airplay-zones). The PipeWire controller is
  // only wired when audio is routed through PipeWire; otherwise zone state is
  // inert (defaults kitchen) and live retarget is unavailable.
  const zoneController = (process.env.RADIOBOX_AUDIO_OUT === 'pipewire')
    ? createPipeWireController()
    : null
  await initZoneState({
    controller: zoneController,
    rerouteContent: reroutePlaybackBody,
    // The AirPlay session follows content: a switch only opens/closes it when
    // something is actually up (an idle session trips the Onkyo's session
    // lockout — see zone.ts HasActiveContentFn).
    hasActiveContent: () => {
      const s = getState().state
      return s === 'playing' || s === 'paused'
    },
  }).catch((err) => {
    app.log.warn({ msg: 'zone state init failed; defaulting to kitchen', err: String(err) })
  })
  // Poll living-room reachability so a mid-stream AirPlay drop falls content
  // back to the kitchen (speaker-zones spec). No-op unless on PipeWire.
  if (zoneController) startLivingRoomMonitor()

  await app.listen({ port: PORT, host: HOST })
  app.log.info(`resolver listening on ${HOST}:${PORT}`)
}

start().catch((err) => {
  console.error(err)
  process.exit(1)
})
