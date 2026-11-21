/**
 * Row H of openspec/changes/resolver-playback-pause-and-respawn-fixes, with
 * rows A and F: a user seek on on-demand content while a stall episode's
 * backoff respawn is booked, or held by the wake's /pause. mpv is gone (the
 * failed attempt exited), so the seek reaches no stream, and the booked
 * respawn is what plays next (row F keeps it as the recovery). The voice seek
 * then ends with the orchestrator's /unpause (row H, orchestrator half), so
 * the respawn must start at the seek's target, not at the stall point: the
 * `playback` delta "A voice seek ends with playback playing" says the episode
 * plays from the new position.
 *
 * Public surface only (ADR 0001 step 1): the /seek route, the Player's
 * exported functions and init* config, against the fake mpv.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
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

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  attrs: Record<string, unknown>
}

/** Watchdog respawns (not give-ups), in order. */
function respawns(): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === 'resolver.mpv.respawn' && o.attrs?.reason !== 'playback_stalled_repeatedly') out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

// ── Harness ──────────────────────────────────────────────────────────────────

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }), { stepMs: 100 })
}

/**
 * /play `ref` (the episode by default), play it healthily to 1003 s, freeze
 * it until the first watchdog respawn, then have that respawn's mpv exit: the
 * next respawn is booked a backoff step later, with mpv gone. Returns the
 * position the booked respawn would start at (the stall point).
 */
async function bookedAfterExit(ref: ContentRef = EPISODE): Promise<number> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  const first: FakeMpvChild = fakeMpv.latest()
  for (let i = 0; i < 3; i++) {
    first.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 15_000 })
  await flushIo()
  const stallPoint = respawns()[0].attrs.last_playback_time as number
  if (ref === EPISODE) expect(fakeMpv.latest().arg('--start')).toBe(String(Math.floor(stallPoint)))
  fakeMpv.latest().exit(2)
  await flushIo()
  expect(getState().state).toBe('loading')
  return stallPoint
}

/** Run the booked respawn and return its mpv. */
async function nextRespawn(children: number): Promise<FakeMpvChild> {
  await advanceUntil(() => fakeMpv.children.length === children + 1, { stepMs: 100, maxMs: 15_000 })
  await flushIo()
  expect(respawns()).toHaveLength(2)
  return fakeMpv.latest()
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

beforeEach(() => {
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
  useFakeClock()
  fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 1000, duration: 3_000 } })
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('row H × rows A/F: a user seek while a backoff respawn is booked moves that respawn', () => {
  // spec: playback/a-voice-rewind-while-a-stall-s-recovery-respawn-is-held-plays-from-the-new-position
  it('the voice path: /pause holds the booking, /seek relative_on_demand -30, then /unpause respawns 30 s before the stall point', async () => {
    const stallPoint = await bookedAfterExit()
    const children = fakeMpv.children.length

    // The wake's /pause holds the booked respawn (row A).
    expect((await drive(pausePlayback())).state).toBe('paused')
    const res = await seek({ mode: 'relative_on_demand', delta_s: -30 })
    expect(res.json()).toMatchObject({ ok: true })
    expect(fakeMpv.children).toHaveLength(children)
    expect(getState().state).toBe('paused')

    // The orchestrator's resume after the voice seek (row H).
    await drive(unpausePlayback())
    const respawned = await nextRespawn(children)
    expect(respawned.url).toBe(EPISODE.url)
    expect(respawned.arg('--start')).toBe(String(Math.floor(stallPoint - 30)))
    expect(respawns()[1].attrs).toMatchObject({ last_playback_time: stallPoint - 30 })
    expect(getState().state).toBe('playing')
  })

  it('a relative seek past the start clamps the respawn to the start', async () => {
    await bookedAfterExit()
    const children = fakeMpv.children.length

    const res = await seek({ mode: 'relative_on_demand', delta_s: -3_600 })
    expect(res.json()).toMatchObject({ ok: true, position_s: 0, clamped: 'begin' })

    const respawned = await nextRespawn(children)
    expect(respawned.hasArg('--start')).toBe(false)
  })

  it('an absolute seek (restart) while the booking is pending respawns at that position', async () => {
    await bookedAfterExit()
    const children = fakeMpv.children.length

    const res = await seek({ position_s: 120 })
    expect(res.json()).toMatchObject({ ok: true, position_s: 120 })

    const respawned = await nextRespawn(children)
    expect(respawned.arg('--start')).toBe('120')
  })

  it('live radio is not moved: an absolute /seek while the booking is pending leaves the respawn at the stall point, rejoining the edge', async () => {
    const stallPoint = await bookedAfterExit(LIVE)
    const children = fakeMpv.children.length

    const res = await seek({ position_s: 30 })
    expect(res.json()).toMatchObject({ ok: true })

    const respawned = await nextRespawn(children)
    expect(respawned.url).toBe(LIVE.url)
    expect(respawned.hasArg('--start')).toBe(false)
    expect(respawns()[1].attrs).toMatchObject({ last_playback_time: stallPoint })
  })
})
