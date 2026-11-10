/**
 * openspec/changes/live-resume-where-paused (decided 2026-11-10, Maz): a live
 * station resumes where it was paused. The orchestrator now unpauses a paused
 * live session in place, and a paused mpv keeps buffering the stream, so after
 * the unpause the listener sits on BBC's master live URL the length of the
 * pause behind live. `live-radio` MODIFIED requirement "Live-radio playback
 * supports returning to the live edge": "back to live" must then really rejoin
 * the live edge. It used to answer "already on the master: no-op", which left
 * the listener behind live with no way back short of stop + play.
 *
 * How far behind is counted from the pauses this mpv has sat through. A wake's
 * listen-window pause (a few seconds) does not count as behind.
 *
 * Public surface only (ADR 0001 step 1): the Player's exported functions and
 * the /seek route against the fake mpv and the fake clock.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

// ── Fixtures ──────────────────────────────────────────────────────────────────

const STATION = 'bbc_radio_fourfm'
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const WW_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL_WW
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs').replace(/\/$/, '')
const UK_MASTER_URL = `${UK_BASE}/${STATION}.m3u8`
const WW_MASTER_URL = `${WW_BASE}/${STATION}.m3u8`

/** Live radio on BBC's UK master URL, as /play builds it. */
const LIVE_UK: ContentRef = {
  url: UK_MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}
const LIVE_WW: ContentRef = { ...LIVE_UK, url: WW_MASTER_URL }

// ── Helpers ───────────────────────────────────────────────────────────────────

let app: FastifyInstance

function backToLive() {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: { mode: 'live_edge' } }))
}

async function subscribed(child: FakeMpvChild): Promise<void> {
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
}

async function playingMaster(ref: ContentRef = LIVE_UK): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  const child = fakeMpv.latest()
  await subscribed(child)
  expect(getState().state).toBe('playing')
  return child
}

async function pause(child: FakeMpvChild): Promise<void> {
  await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
  expect(child.properties.pause).toBe(true)
}

/** /unpause resumes the same mpv: nothing killed, nothing spawned. */
async function unpauseInPlace(child: FakeMpvChild): Promise<void> {
  const spawned = fakeMpv.children.length
  await drive(unpausePlayback())
  await flushIo()
  expect(fakeMpv.children).toHaveLength(spawned)
  expect(child.signals).toEqual([])
  expect(child.properties.pause).toBe(false)
  expect(getState().state).toBe('playing')
}

/** Pause `child` for `seconds`, then resume it in place. */
async function pausedFor(child: FakeMpvChild, seconds: number): Promise<void> {
  await pause(child)
  await advance(seconds * 1000, { stepMs: 500 })
  await unpauseInPlace(child)
}

/** The one live mpv, which replaced `old` on `url` with no start position. */
function rejoinedLive(old: FakeMpvChild, url: string): FakeMpvChild {
  expect(old.signals).toEqual(['SIGTERM'])
  const alive = fakeMpv.children.filter((c) => !c.exited)
  expect(alive).toHaveLength(1)
  const child = alive[0]
  expect(child).not.toBe(old)
  expect(child.url).toBe(url)
  expect(child.arg('--start')).toBeUndefined()
  return child
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  fakeMpv.reset()
})

function setup(): void {
  useFakeClock()
  fakeMpv.defaults({ autoPlay: true })
}

// ── Back to live after a pause ───────────────────────────────────────────────

describe('back to live on the master after a pause left the listener behind live', () => {
  it('resumed 60 s behind: kills the delayed master and spawns it afresh at the live edge', async () => {
    setup()
    const master = await playingMaster()
    await pausedFor(master, 60)

    const res = await backToLive()

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    rejoinedLive(master, UK_MASTER_URL)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION, title: 'BBC Radio 4' })
  })

  it('the rejoined master is at the live edge: a second back to live is a no-op', async () => {
    setup()
    const master = await playingMaster()
    await pausedFor(master, 60)
    expect((await backToLive()).json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    await flushIo()
    const rejoined = fakeMpv.latest()

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: false, mode: 'live_edge' })
    expect(fakeMpv.children).toHaveLength(2)
    expect(rejoined.signals).toEqual([])
  })

  it('several pauses add up: three 10 s pauses leave the listener 30 s behind', async () => {
    setup()
    const master = await playingMaster()
    await pausedFor(master, 10)
    await advance(5_000, { stepMs: 500 })
    await pausedFor(master, 10)
    await advance(5_000, { stepMs: 500 })
    await pausedFor(master, 10)

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    rejoinedLive(master, UK_MASTER_URL)
  })

  it('a WW (degraded) session rejoins on the WW master, never the UK one', async () => {
    setup()
    const master = await playingMaster(LIVE_WW)
    await pausedFor(master, 60)

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    rejoinedLive(master, WW_MASTER_URL)
  })

  it('while still paused: the master is replaced paused, and /unpause then plays from the live edge', async () => {
    setup()
    const master = await playingMaster()
    await pause(master)
    await advance(60_000, { stepMs: 500 })

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    const fresh = rejoinedLive(master, UK_MASTER_URL)
    expect(fresh.properties.pause).toBe(true)
    expect(getState().state).toBe('paused')

    await unpauseInPlace(fresh)
    // It was spawned at the live edge a moment ago: not behind.
    expect((await backToLive()).json()).toEqual({ ok: true, swapped: false, mode: 'live_edge' })
    expect(fresh.signals).toEqual([])
  })

  it('a master spawned paused falls behind from its spawn: left paused 25 s more, back to live replaces it again', async () => {
    setup()
    const master = await playingMaster()
    await pause(master)
    await advance(60_000, { stepMs: 500 })
    expect((await backToLive()).json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    const fresh = rejoinedLive(master, UK_MASTER_URL)
    expect(fresh.properties.pause).toBe(true)

    // Still paused: the replacement buffers from its own spawn and drifts behind.
    await advance(25_000, { stepMs: 500 })
    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    const fresher = rejoinedLive(fresh, UK_MASTER_URL)
    expect(fresher.properties.pause).toBe(true)
  })
})

// Guards on the unchanged half of the rule (these two also passed before
// live-resume-where-paused): a threshold of 0, or a count that survives a
// respawn, would turn every "back to live" after a wake into a kill+respawn.
describe('back to live on the master at the live edge stays a no-op', () => {
  it('after a wake-length pause (5 s): swapped false, the same mpv plays on', async () => {
    setup()
    const master = await playingMaster()
    await pausedFor(master, 5)

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: false, mode: 'live_edge' })
    expect(fakeMpv.children).toHaveLength(1)
    expect(master.signals).toEqual([])
  })

  it('a fresh /play of the station clears an earlier pause: not behind', async () => {
    setup()
    const first = await playingMaster()
    await pausedFor(first, 60)
    const second = await playingMaster()
    expect(second).not.toBe(first)

    const res = await backToLive()

    expect(res.json()).toEqual({ ok: true, swapped: false, mode: 'live_edge' })
    expect(second.signals).toEqual([])
  })
})
