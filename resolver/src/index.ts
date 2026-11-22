import 'dotenv/config'
import { randomUUID } from 'node:crypto'
import Fastify from 'fastify'
import { runWithTurnId } from './span.js'
import { launchBrowser, getPage, getBrowserStatus } from './browser.js'
import { loginWithEnvCredentials, initAuthState, getSessionInfo } from './auth.js'
import { getServiceHealth } from './health.js'
import { getState } from './playback.js'
import { reroutePlaybackBody } from './spawnPlayback.js'
import { registerResolveRoute } from './resolveRoute.js'
import { registerPlayRoute } from './playRoute.js'
import { registerBrowserRoutes } from './browserRoutes.js'
import { createRefresher } from './catalog/refresher.js'
import { ProgrammesIndexRefresher } from './catalog/programmesCrawler.js'
import { setCatalogCache, setProgrammesIndex } from './mergedSearch.js'
import { registerCatalogMatchRoute } from './catalogMatchRoute.js'
import { registerProgrammesRoute } from './programmesRoute.js'
import { EpisodeMemory } from './episodeMemory.js'
import { createResolver } from './resolver/index.js'
import { resolveStationId } from './catalog.js'
import { getVpnReadiness, getLiveFeedDecision, startVpnReadinessLog } from './vpn.js'
import { getCookieHeader } from './cookieJar.js'
import { registerLiveShimRoute } from './liveShimRoute.js'
import { initZoneState, createPipeWireController, startLivingRoomMonitor } from './zone.js'
import { attachEpisodeMemory } from './episodeMemoryHooks.js'
import { resolverPort } from './urls.js'

const PORT = resolverPort()
const HOST = process.env.HOST ?? '0.0.0.0'
// Debug-only /snapshot + /evaluate (on for the dev/CI VMs, off on the Pi).
const DEBUG_ROUTES = process.env.RADIOBOX_RESOLVER_DEBUG_ROUTES === '1'

const app = Fastify({ logger: true })

app.addHook('onRequest', (req, _reply, done) => {
  const headerTurnId = req.headers['x-radiobox-turn'] as string | undefined
  const turnId = headerTurnId ?? randomUUID()
  const origin: 'inherited' | 'self' = headerTurnId ? 'inherited' : 'self'
  runWithTurnId(turnId, origin, req.log, done)
})

// ── /navigate, /snapshot, /action, /search, /evaluate, /resolve/on-demand ────

registerBrowserRoutes(app, { debugRoutes: DEBUG_ROUTES })

// ── Resolver (T1→T2→T3 cascade) ───────────────────────────────────────────────

const resolver = createResolver({
  getPage,
  getBrowserStatus: () => {
    const s = getBrowserStatus()
    return { state: s.state, lastError: s.lastError }
  },
  resolveStationId,
  getVpnReadiness,
  getLiveFeedDecision,
  getCookieHeader,
  log: {
    info: (obj, msg) => app.log.info(obj, msg),
    warn: (obj, msg) => app.log.warn(obj, msg),
  },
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

registerLiveShimRoute(app)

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
