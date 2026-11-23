/**
 * Row I of openspec/changes/resolver-playback-pause-and-respawn-fixes: `error`
 * does not end the Playout, and a seek out of `error` starts a fresh stall
 * ledger (decided 2026-09-29, Maz). `live-radio` ADDED requirement "A seek out
 * of `error` starts a fresh stall episode".
 *
 * A guard (task 9.1): green before row F's fix because every swap seek
 * changes the URL, and row F removes that URL rule; row F's `/seek` reset must
 * keep it green. After the watchdog gives up (`error` /
 * playback_stalled_repeatedly), a swap seek respawns the content, and a stall
 * on the new stream gets `consecutive` 1, the full backoff and a fresh
 * 10-minute ceiling, not an immediate give-up.
 *
 * The fresh ledger comes from the seek, not from its answer: a rewind whose
 * shim never reports a duration answers `ok: false` after its 5 s wait, but
 * the shim it spawned plays on, and its stalls get the fresh ledger too. A
 * rewind whose shim fails to spawn (the BBC cookie jar unreadable) is a
 * failed fresh attempt (`playback_respawn_failed`), not a second give-up of
 * the expired episode.
 *
 * Not here: an in-stream seek does not leave `error` (task 9.3, a record-only
 * finding), pinned by stall.test.ts "an in-stream seek is accepted from
 * error, reaches the stalled mpv, and does not leave error".
 *
 * Public surface only (ADR 0001 step 1): the /seek route, the Player's
 * exported functions and init* config, against the fake mpv; Chromium is
 * faked at its CDP boundary (`playwright`) and launched by playerWiring.ts.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

// Chromium over CDP: a browser whose BBC cookie jar can be taken down (as while
// the browser relaunches, when every context read throws).
const cdp = vi.hoisted(() => {
  const jar = { down: false }
  const context = {
    cookies: async () => {
      if (jar.down) throw new Error('Target page, context or browser has been closed')
      return [{ name: 'ckns_atkn', value: 'token' }]
    },
    newPage: async () => ({ evaluate: async () => 'probably' }),
    close: async () => {},
  }
  const browser = { version: () => 'fake-chromium', newContext: async () => context, on: () => {}, close: async () => {} }
  return { jar, chromium: { connectOverCDP: async () => browser } }
})
vi.mock('playwright', async (orig) => ({ ...(await orig<typeof import('playwright')>()), chromium: cdp.chromium }))

import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { fakeMpv, useFakeClock, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import { wirePlayer, type PlayerWiring } from '../../support/playerWiring.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

const TEN_MINUTES_MS = 600_000

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  t_start_unix_ns: number
  attrs: Record<string, unknown>
}

function respawnSpans(): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === 'resolver.mpv.respawn') out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

const respawns = (): Span[] => respawnSpans().filter((s) => s.attrs.reason !== 'playback_stalled_repeatedly')
const giveUps = (): Span[] => respawnSpans().filter((s) => s.attrs.reason === 'playback_stalled_repeatedly')
const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)

// ── Harness ──────────────────────────────────────────────────────────────────

let app: FastifyInstance
let wiring: PlayerWiring | null = null
let zoneDir: string

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }), { stepMs: 100 })
}

async function playMaster(ref: ContentRef = LIVE): Promise<void> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
}

/** The stall persists through every respawn until the watchdog's tick gives up. */
async function untilGiveUp(count: number): Promise<number> {
  await advanceUntil(() => giveUps().length === count, { stepMs: 500, maxMs: 700_000 })
  await flushIo()
  expect(getState()).toMatchObject({ state: 'error' })
  expect(getState().error?.message).toContain('playback_stalled_repeatedly')
  return Date.now()
}

/**
 * The stream the seek out of `error` landed on stalls too. Its episode is
 * fresh: attempt 1 at once, then the full backoff (5, 10, 20 s steps), and
 * the next give-up 10 minutes after its own first stall, counting only its
 * own attempts.
 */
async function expectFreshLedger(respawnsBefore: number): Promise<void> {
  await advanceUntil(() => respawns().length === respawnsBefore + 4, { stepMs: 100, maxMs: 120_000 })
  const fresh = respawns().slice(respawnsBefore)
  expect(fresh.map((s) => s.attrs.consecutive)).toEqual([1, 2, 3, 4])
  expect(fresh.every((s) => s.attrs.reason === 'stall')).toBe(true)
  const gaps = fresh.slice(1).map((s, i) => startMs(s) - startMs(fresh[i]))
  expect(gaps[0]).toBeGreaterThanOrEqual(5_000)
  expect(gaps[1]).toBeGreaterThanOrEqual(10_000)
  expect(gaps[2]).toBeGreaterThanOrEqual(20_000)
  expect(getState().state).toBe('playing')

  const gaveUpAt = await untilGiveUp(2)
  expect(gaveUpAt - startMs(fresh[0])).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
  const attempts = respawns().length - respawnsBefore
  expect(giveUps()[1].attrs).toMatchObject({ attempts, consecutive: attempts + 1 })
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'rowI-behaviour-'))
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
  rmSync(zoneDir, { recursive: true, force: true })
})

beforeEach(() => {
  cdp.jar.down = false
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
  useFakeClock()
  // The auto-swap's HEAD probe (not expected to fire: the shim playhead is far from its edge).
  vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: 200 })))
  // Every mpv is frozen (playback-time never advances): the stall persists.
  fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
  fakeMpv.onSpawn((c) => {
    if (isShim(c)) c.setProperty('duration', 3_600)
  })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('a seek out of error starts a fresh stall episode', () => {
  it('/seek relative_back_from_live on the master after the give-up respawns onto the shim with a fresh ledger', async () => {
    await playMaster()
    await untilGiveUp(1)
    const before = respawns().length
    const children = fakeMpv.children.length

    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(res.json()).toEqual({ ok: true, rewound_s: 60, swapped: true })
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(isShim(fakeMpv.latest())).toBe(true)
    await flushIo()
    expect(getState().state).toBe('playing')

    await expectFreshLedger(before)
  })

  it('/seek live_edge on the shim after the give-up respawns onto the master with a fresh ledger', async () => {
    await playMaster()
    const rewind = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(rewind.json()).toMatchObject({ ok: true, swapped: true })
    await untilGiveUp(1)
    expect(isShim(fakeMpv.latest())).toBe(true)
    const before = respawns().length
    const children = fakeMpv.children.length

    const res = await seek({ mode: 'live_edge' })
    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(isShim(fakeMpv.latest())).toBe(false)
    await flushIo()
    expect(getState().state).toBe('playing')

    await expectFreshLedger(before)
  })

  // spec: live-radio/back-to-live-after-a-give-up-gets-the-full-retry-schedule-again
  it('back to live after the give-up restarts the retry schedule: consecutive 1, the 5/10/20/30 s backoff, and the next give-up 10 minutes after the new first stall', async () => {
    await playMaster()
    const rewind = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(rewind.json()).toMatchObject({ ok: true, swapped: true })
    await untilGiveUp(1)
    const before = respawns().length

    const res = await seek({ mode: 'live_edge' })
    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    expect(isShim(fakeMpv.latest())).toBe(false)
    await flushIo()
    expect(getState().state).toBe('playing')

    // The master stalls again: five respawns reach the repeating 30 s step.
    await advanceUntil(() => respawns().length === before + 5, { stepMs: 100, maxMs: 180_000 })
    const fresh = respawns().slice(before)
    expect(fresh.map((s) => s.attrs.consecutive)).toEqual([1, 2, 3, 4, 5])
    expect(giveUps()).toHaveLength(1)
    const gaps = fresh.slice(1).map((s, i) => startMs(s) - startMs(fresh[i]))
    // Each respawn waits at least its step; the new mpv's own stall
    // detection (6 s) can add a little, but never a whole further step.
    const steps = [5_000, 10_000, 20_000, 30_000]
    gaps.forEach((gap, i) => {
      expect(gap).toBeGreaterThanOrEqual(steps[i])
      expect(gap).toBeLessThan(steps[i] + 8_000)
    })

    const gaveUpAt = await untilGiveUp(2)
    const sinceFirstStall = gaveUpAt - startMs(fresh[0])
    expect(sinceFirstStall).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
    expect(sinceFirstStall).toBeLessThan(TEN_MINUTES_MS + 2_000)
  })

  // spec: live-radio/a-rewind-after-a-give-up-starts-fresh-even-when-it-fails
  it('a rewind from the master after the give-up whose shim never reports a duration still answers ok (positioned spawn), and the shim it started gets a fresh ledger', async () => {
    // Every shim manifest reports no duration: the target rides on the spawn,
    // so the rewind still answers ok with the requested rewind.
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', undefined)
    })
    await playMaster()
    await untilGiveUp(1)
    const before = respawns().length
    const children = fakeMpv.children.length

    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(res.json()).toEqual({ ok: true, rewound_s: 60, swapped: true })
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(isShim(fakeMpv.latest())).toBe(true)
    expect(fakeMpv.latest().arg('--start')).toBe('-60')
    await flushIo()
    expect(getState().state).toBe('playing')

    await expectFreshLedger(before)
  })

  it('a rewind from the master after the give-up whose shim fails to spawn is a failed fresh attempt, not a second give-up', async () => {
    // The browser session is up (as index.ts's start() launches it), so the
    // station's spawns read the BBC cookie jar.
    wiring = await wirePlayer({ audioOut: 'alsa', zoneStatePath: join(zoneDir, 'zone.json'), browser: true })
    await playMaster({ ...LIVE, cookieRequired: true })
    await untilGiveUp(1)
    const master = fakeMpv.latest()
    const children = fakeMpv.children.length

    cdp.jar.down = true
    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(res.json()).toMatchObject({ ok: false, error: { kind: 'internal', message: 'Target page, context or browser has been closed' } })
    await flushIo()

    expect(master.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(children)
    // playback_respawn_failed, as for a fresh /play that fails.
    expect(getState()).toMatchObject({ state: 'error', error: { message: 'mpv replacement failed: Target page, context or browser has been closed' } })
    expect(giveUps()).toHaveLength(1)
  })

  // spec: live-radio/a-rewind-after-a-give-up-starts-fresh-even-when-it-fails
  it('a rewind after the give-up whose shim fails to spawn stays a failed replacement: still no second give-up once the expired episode would have ended', async () => {
    wiring = await wirePlayer({ audioOut: 'alsa', zoneStatePath: join(zoneDir, 'zone.json'), browser: true })
    await playMaster({ ...LIVE, cookieRequired: true })
    await untilGiveUp(1)
    const children = fakeMpv.children.length

    cdp.jar.down = true
    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(res.json()).toMatchObject({ ok: false })
    await flushIo()
    const failed = 'mpv replacement failed: Target page, context or browser has been closed'
    expect(getState()).toMatchObject({ state: 'error', error: { message: failed } })

    // A further ten minutes and more: no watchdog respawn, no second give-up,
    // and /state still reports the failed replacement.
    const respawnsBefore = respawns().length
    const until = Date.now() + TEN_MINUTES_MS + 60_000
    await advanceUntil(() => Date.now() >= until || giveUps().length > 1, { stepMs: 1_000, maxMs: TEN_MINUTES_MS + 120_000 })
    await flushIo()
    expect(giveUps()).toHaveLength(1)
    expect(respawns()).toHaveLength(respawnsBefore)
    expect(fakeMpv.children).toHaveLength(children)
    expect(getState()).toMatchObject({ state: 'error', error: { message: failed } })
  })
})
