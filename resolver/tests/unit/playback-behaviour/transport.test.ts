/**
 * The mpv IPC transport, pinned through the Player's public surface against
 * a fake mpv serving real IPC on a unix socket (tests/support/fakeMpv.ts).
 *
 * Programme step 1 (.scratch/architecture-debt-survey/07-…, "Step 1 — test
 * harness"): the refactor units must leave this file byte-for-byte unchanged,
 * so it imports only the Player's exported functions and init* config, and
 * mocks only process/timer boundaries — never a resolver module.
 */
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { existsSync } from 'node:fs'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, drive, flushIo, waitUntil } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  seekPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

/** Track whether a promise has settled, without awaiting it. */
function track<T>(p: Promise<T>): { promise: Promise<T>; settled: () => boolean } {
  let done = false
  const promise = p.then(
    (v) => { done = true; return v },
    (e) => { done = true; throw e },
  )
  promise.catch(() => {})
  return { promise, settled: () => done }
}

/** /play the episode against an immediately-listening fake mpv and wait for its subscriptions. */
async function playConnected() {
  await drive(startPlayback(EPISODE))
  const child = fakeMpv.latest()
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  return child
}

beforeAll(() => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  fakeMpv.reset()
})

describe('mpv IPC message framing', () => {
  it('applies a property-change split across two socket writes once the line is complete', async () => {
    const child = await playConnected()
    expect(getState().state).toBe('loading')

    const frame = JSON.stringify({ event: 'property-change', id: child.observedId('idle-active'), name: 'idle-active', data: false }) + '\n'
    child.writeRaw(frame.slice(0, 25))
    await flushIo()
    expect(getState().state).toBe('loading')

    child.writeRaw(frame.slice(25))
    await flushIo()
    expect(getState().state).toBe('playing')
  })

  it('applies every message when two arrive in one socket write', async () => {
    const child = await playConnected()

    child.writeRaw(
      JSON.stringify({ event: 'property-change', id: child.observedId('idle-active'), name: 'idle-active', data: false }) + '\n' +
      JSON.stringify({ event: 'property-change', id: child.observedId('playback-time'), name: 'playback-time', data: 42.5 }) + '\n',
    )
    await flushIo()

    expect(getState().state).toBe('playing')
    expect(getState().mediaTime).toBe(42.5)
  })
})

describe('mpv IPC reply routing', () => {
  it('answers a request with the reply carrying its request_id, not whichever reply arrives first', async () => {
    const child = await playConnected()
    child.play()
    child.setProperty('time-pos', 100)
    child.setProperty('duration', 3600)
    const stale = child.commandsNamed('observe_property')[0].request_id!
    // A stray reply for an already-settled request lands just before the real one.
    child.respond(['get_property', 'time-pos'], (_cmd, c) => {
      c.emitEvent({ request_id: stale, error: 'success', data: 9999 })
      return undefined
    }, { once: true })

    const result = await seekPlayback(undefined, 'relative_on_demand', 10)

    expect(result).toEqual({ ok: true, positionS: 110, clamped: null })
    expect(child.sent('seek')).toEqual([['seek', 110, 'absolute']])
  })
})

describe('mpv IPC command timeout', () => {
  it('treats an unanswered get_property as unavailable after 1 s; its late reply does not answer the next request', async () => {
    useFakeClock()
    const child = await playConnected()
    child.play()
    child.setProperty('time-pos', 100)
    child.setProperty('duration', 3600)
    const held = child.hold(['get_property', 'time-pos'])

    const seek = track(seekPlayback(undefined, 'relative_on_demand', 10))
    await held.received
    await advance(999)
    expect(seek.settled()).toBe(false)
    expect(child.sent('get_property')).toEqual([['get_property', 'time-pos']])

    await advance(1)
    expect(seek.settled()).toBe(true)
    // time-pos came back as unavailable: the seek goes relative with no clamp signal.
    await expect(drive(seek.promise)).resolves.toEqual({ ok: true, clamped: null })
    expect(child.sent('seek')).toEqual([['seek', 10, 'relative']])

    // The next request works: the timed-out request's late reply, arriving
    // while the next request is outstanding, is not taken as its answer.
    child.respond(['get_property', 'time-pos'], () => {
      held.release({ data: 9999 })
      return undefined
    }, { once: true })
    await expect(drive(seekPlayback(undefined, 'relative_on_demand', 10))).resolves.toEqual({ ok: true, positionS: 110, clamped: null })
    expect(child.sent('seek')).toEqual([['seek', 10, 'relative'], ['seek', 110, 'absolute']])
  })

  it('rejects an unanswered command after 1 s and keeps serving the next one', async () => {
    useFakeClock()
    const child = await playConnected()
    child.play()
    await flushIo()
    child.hold(['set_property', 'pause'])

    const pause = track(pausePlayback())
    await child.waitForCommand(['set_property', 'pause'])
    await advance(999)
    expect(pause.settled()).toBe(false)
    await advance(1)
    expect(pause.settled()).toBe(true)
    await expect(pause.promise).rejects.toThrow('mpv IPC command timed out')

    const from = child.commands.length
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
    expect(child.commands.slice(from).map((c) => c.command)).toEqual([
      ['set_property', 'pause', true],
      ['set_property', 'ao', 'null'],
    ])
  })
})

describe('mpv IPC connect retry (10 × 200 ms)', () => {
  it('connects to a socket that appears just before the 10th attempt', async () => {
    useFakeClock()
    fakeMpv.defaults({ listen: 'manual' })
    const play = track(startPlayback(EPISODE))
    await advance(1_799)
    expect(play.settled()).toBe(false)
    const child = fakeMpv.latest()
    child.listen()

    await advance(1)
    expect(child.connections).toBe(1)
    expect(play.settled()).toBe(true)
    await play.promise
    expect(child.sent('observe_property').map((c) => c[2])).toEqual([
      'pause', 'idle-active', 'playback-time', 'duration', 'eof-reached', 'media-title',
    ])
    child.play()
    await flushIo()
    expect(getState().state).toBe('playing')
  })

  it('gives up after the 10th attempt: /play still resolves loading, and IPC stays silent', async () => {
    useFakeClock()
    fakeMpv.defaults({ listen: 'manual' })
    const play = track(startPlayback(EPISODE))
    await advance(1_801)
    const child = fakeMpv.latest()
    child.listen()

    await advance(198)
    expect(play.settled()).toBe(false)
    await advance(1)
    expect(play.settled()).toBe(true)
    await expect(play.promise).resolves.toMatchObject({ state: 'loading' })

    await advance(1_000)
    expect(child.connections).toBe(0)
    // Commands go nowhere: the seek is accepted optimistically, unsent.
    await expect(drive(seekPlayback(30, 'absolute'))).resolves.toEqual({ ok: true, positionS: 30 })
    expect(child.commands).toEqual([])
    expect(getState().state).toBe('loading')
  })

  it('retries a refused connection (a stale socket file) until mpv listens', async () => {
    useFakeClock()
    fakeMpv.leaveStaleSocket()
    fakeMpv.defaults({ listen: 'manual' })
    const play = track(startPlayback(EPISODE))
    await advance(1_000)
    expect(play.settled()).toBe(false)
    const child = fakeMpv.latest()
    expect(child.connections).toBe(0)
    child.listen()

    await drive(play.promise, { maxMs: 1_000 })
    expect(child.connections).toBe(1)
    child.play()
    await flushIo()
    expect(getState().state).toBe('playing')
  })
})

describe('mpv kill and the IPC socket file', () => {
  it('stop SIGTERMs mpv and unlinks the socket file mpv left behind', async () => {
    const child = await playConnected()
    child.play()
    await flushIo()
    expect(existsSync(fakeMpv.socketPath)).toBe(true)

    await expect(stopPlayback()).resolves.toMatchObject({ state: 'idle' })

    expect(child.signals).toEqual(['SIGTERM'])
    expect(child.exited).toBe(true)
    expect(existsSync(fakeMpv.socketPath)).toBe(false)
  })

  it('SIGKILLs an mpv that ignores SIGTERM after the 2 s grace, and unlinks its socket without waiting for it to exit', async () => {
    useFakeClock()
    // Wedged (uninterruptible sleep): not even SIGKILL ends it promptly, so
    // no 'exit' arrives — the grace path itself must unlink the socket.
    fakeMpv.defaults({ unkillable: true })
    const child = await playConnected()
    child.play()
    await flushIo()

    const stop = track(stopPlayback())
    await child.waitForCommand('stop')
    await advance(500)
    await waitUntil(() => child.signals.length === 1)
    expect(child.signals).toEqual(['SIGTERM'])
    await advance(1_999)
    expect(stop.settled()).toBe(false)
    expect(existsSync(fakeMpv.socketPath)).toBe(true)

    await advance(1)
    expect(stop.settled()).toBe(true)
    expect(child.signals).toEqual(['SIGTERM', 'SIGKILL'])
    await expect(stop.promise).resolves.toMatchObject({ state: 'idle' })
    expect(child.exited).toBe(false)
    expect(existsSync(fakeMpv.socketPath)).toBe(false)
  })
})

describe('switching live station: radio4 to radio6music', () => {
  const RADIO4: ContentRef = {
    url: 'https://live.example.invalid/bbc_radio_fourfm/master.m3u8',
    title: 'BBC Radio 4',
    source: 'tier2',
    tier: 'tier2',
    cookieRequired: false,
  }
  const RADIO6: ContentRef = {
    url: 'https://live.example.invalid/bbc_6music/master.m3u8',
    title: 'BBC Radio 6 Music',
    source: 'tier2',
    tier: 'tier2',
    cookieRequired: false,
  }

  // spec: content-resolution-service/switching-from-radio4-to-radio6music-kills-the-prior-mpv
  it('SIGTERMs the radio4 mpv, SIGKILLs it after the 2 s grace, spawns radio6music through loading to playing', async () => {
    useFakeClock()
    // The radio4 mpv ignores SIGTERM, so the grace runs out and SIGKILL follows.
    fakeMpv.defaults({ ignoreSigterm: true })
    await drive(startPlayback(RADIO4))
    const radio4 = fakeMpv.latest()
    await radio4.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
    radio4.play()
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', title: 'BBC Radio 4' })
    fakeMpv.defaults({ ignoreSigterm: false })

    const play = track(startPlayback(RADIO6))
    await waitUntil(() => radio4.signals.length === 1)
    expect(radio4.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children.length).toBe(1)
    await advance(1_999)
    expect(radio4.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children.length).toBe(1)

    await advance(1)
    expect(radio4.signals).toEqual(['SIGTERM', 'SIGKILL'])
    // The device-release settle before the next spawn.
    await advance(300)
    await waitUntil(() => fakeMpv.children.length === 2)
    const radio6 = fakeMpv.latest()
    expect(radio6).not.toBe(radio4)
    expect(radio6.url).toBe(RADIO6.url)

    await expect(drive(play.promise)).resolves.toMatchObject({ state: 'loading' })
    await radio6.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
    await flushIo()
    expect(getState()).toMatchObject({ state: 'loading', title: 'BBC Radio 6 Music' })

    radio6.play()
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', title: 'BBC Radio 6 Music' })
  })
})
