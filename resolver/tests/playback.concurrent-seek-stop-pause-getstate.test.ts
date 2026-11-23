/**
 * Playback serial queue: stop/pause and seek/pause run one after the other,
 * and getState() stays outside the queue.
 *
 * The stop/pause and seek/pause cases drive the real stop, pause and seek
 * bodies against a fake mpv (sendIpcCommand / killMpv seams). Each IPC call
 * takes a little time, the kill closes the socket, and an IPC call on a closed
 * socket fails the way a real one would, so an op that ran outside the queue
 * shows up as interleaved IPC or as a closed-socket error.
 */

import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import Fastify from 'fastify'
import {
  initAudioOut,
  startPlayback,
  stopPlayback,
  pausePlayback,
  getState,
  setNullAudioPlaybackActive,
  __setPlaybackStateForTests,
  __setContentRefForTests,
  __playbackSerialForTests,
  type ContentRef,
} from '../src/playback.js'
import { registerPlayRoute } from '../src/playRoute.js'
import { parseMpvMessages } from '../src/mpvEvents.js'
import { __setKillMpvForTests, __setMpvProcessForTests } from '../src/mpvProcess.js'
import { __setSendIpcCommandForTests, __setGetMpvPropertyForTests } from '../src/mpvIpc.js'
import { __resetWatchdogStateForTests } from '../src/watchdog.js'
import { __resetVolumeStateForTests } from '../src/volume.js'
import { makeStubResolver } from './helpers/stubResolver.js'

const STUB_REF: ContentRef = {
  url: 'http://example.invalid/x.m3u8',
  title: 'test',
  source: 'tier2',
}

// An on-demand BBC episode served as HLS (no stationId: not live radio).
const BBC_HLS_REF: ContentRef = {
  url: 'https://example.invalid/bbc/episode/master.m3u8',
  title: 'BBC episode',
  source: 'tier2',
}

const VALID_STATES = ['idle', 'stopped', 'playing', 'paused']
const IPC_LATENCY_MS = 20
const PREVIOUS_POSITION_S = 600

interface IpcEvent { at: number; what: string }

/** A fake mpv: IPC takes IPC_LATENCY_MS, the kill closes the socket. */
function installFakeMpv() {
  const events: IpcEvent[] = []
  const ipcErrors: string[] = []
  const mpv = { socketOpen: true, timePos: PREVIOUS_POSITION_S, paused: false }
  const fakeProcess = { exitCode: null as number | null }
  __setMpvProcessForTests(fakeProcess)

  __setSendIpcCommandForTests(async (cmd) => {
    const args = cmd.command as unknown[]
    const name = args[0] === 'set_property' ? `set_property:${String(args[1])}` : String(args[0])
    if (!mpv.socketOpen) {
      const msg = 'IPC command failed: socket closed'
      ipcErrors.push(msg)
      throw new Error(msg)
    }
    events.push({ at: Date.now(), what: `${name}:start` })
    await new Promise<void>((r) => setTimeout(r, IPC_LATENCY_MS))
    if (!mpv.socketOpen) {
      const msg = 'IPC command failed: write EPIPE'
      ipcErrors.push(msg)
      throw new Error(msg)
    }
    if (name === 'set_property:pause' && args[2] === true) {
      mpv.paused = true
      // mpv reports the change the way it does on the real socket.
      parseMpvMessages(JSON.stringify({ event: 'property-change', id: 1, name: 'pause', data: true }) + '\n')
    }
    if (name === 'seek' && args[2] === 'absolute') mpv.timePos = Number(args[1])
    events.push({ at: Date.now(), what: `${name}:end` })
  })
  __setGetMpvPropertyForTests(async <T,>(property: string) =>
    (property === 'time-pos' ? mpv.timePos : null) as T | null)
  __setKillMpvForTests(async () => {
    events.push({ at: Date.now(), what: 'kill' })
    mpv.socketOpen = false
    fakeProcess.exitCode = 0
  })
  return { events, ipcErrors, mpv, names: () => events.map((e) => e.what) }
}

function resetSeams() {
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setGetMpvPropertyForTests(null)
  __setMpvProcessForTests(null)
  __setContentRefForTests(null)
  __resetWatchdogStateForTests()
}

/** Start an mpv-backed (not null-audio) session that is `playing`. */
function startFakeSession(ref: ContentRef) {
  setNullAudioPlaybackActive(false)
  __resetWatchdogStateForTests()
  __setContentRefForTests(ref)
  __setPlaybackStateForTests('playing')
  return installFakeMpv()
}

describe('playback serial queue — concurrent stop and pause', () => {
  beforeEach(async () => {
    initAudioOut('null')
    __resetVolumeStateForTests()
    resetSeams()
    setNullAudioPlaybackActive(false)
    await stopPlayback()
  })
  afterEach(resetSeams)

  const expectedRuns: Record<string, string[]> = {
    // Stop tears mpv down; the pause behind it finds no mpv and sends no IPC.
    'stop,pause': ['stop:start', 'stop:end', 'kill', 'op:stop', 'op:pause'],
    // Pause finishes its IPC and its tail before stop touches mpv.
    'pause,stop': ['set_property:pause:start', 'set_property:pause:end', 'op:pause', 'stop:start', 'stop:end', 'kill', 'op:stop'],
  }

  for (const order of [['stop', 'pause'], ['pause', 'stop']] as const) {
    // spec: playback/concurrent-stop-and-pause-leave-the-state-machine-coherent
    it(`stop and pause in one tick (${order.join(' then ')}) run one after the other and leave a coherent state`, async () => {
      const fake = startFakeSession(STUB_REF)
      const submit = (op: 'stop' | 'pause') =>
        (op === 'stop' ? stopPlayback() : pausePlayback()).then((s) => {
          fake.events.push({ at: Date.now(), what: `op:${op}` })
          return s
        })

      // Same synchronous block: no await between the two submissions.
      const results = await Promise.allSettled([submit(order[0]), submit(order[1])])

      expect(fake.names()).toEqual(expectedRuns[order.join(',')])
      for (const r of results) {
        expect(r.status).toBe('fulfilled')
        if (r.status === 'rejected') {
          expect(String(r.reason)).not.toMatch(/mpvProcess|null|socket|EPIPE/i)
        }
      }
      expect(fake.ipcErrors).toEqual([])
      expect(VALID_STATES).toContain(getState().state)
      expect(getState().state).toBe('idle')
    })
  }
})

describe('playback serial queue — POST /seek and POST /pause together', () => {
  let app: ReturnType<typeof Fastify>

  beforeEach(async () => {
    __resetVolumeStateForTests()
    resetSeams()
    app = Fastify({ logger: false })
    // Registers /pause, /stop, /state and /seek.
    registerPlayRoute(app, { resolver: makeStubResolver() })
    await app.ready()
    initAudioOut('null')
    setNullAudioPlaybackActive(false)
    await stopPlayback()
  })

  afterEach(async () => {
    resetSeams()
    await app.close()
  })

  for (const sent of [['seek', 'pause'], ['pause', 'seek']] as const) {
    // spec: playback/post-seek-serialises-with-pause
    it(`POST /seek {position_s: 0} and POST /pause {} sent ${sent.join(' then ')} run one after the other and end paused`, async () => {
      const fake = startFakeSession(BBC_HLS_REF)
      const post = (op: 'seek' | 'pause') => app.inject({
        method: 'POST',
        url: op === 'seek' ? '/seek' : '/pause',
        payload: op === 'seek' ? { position_s: 0 } : {},
      })

      // Same synchronous block: no await between the two requests.
      const responses = await Promise.allSettled([post(sent[0]), post(sent[1])])

      // The queue may take them in either order, but never interleaved.
      const names = fake.names()
      const seekFirst = ['seek:start', 'seek:end', 'set_property:pause:start', 'set_property:pause:end']
      const pauseFirst = ['set_property:pause:start', 'set_property:pause:end', 'seek:start', 'seek:end']
      expect([seekFirst, pauseFirst]).toContainEqual(names)
      if (names[0] === 'set_property:pause:start') {
        // The pause body ends with a 200 ms wait for mpv's property event; the
        // seek waited for the whole body, not just its IPC call.
        const pauseEnd = fake.events[1].at
        const seekStart = fake.events[2].at
        expect(seekStart - pauseEnd).toBeGreaterThanOrEqual(195)
      }

      // Both requests succeed; no IPC hit a closed socket.
      const [seekRes, pauseRes] = sent[0] === 'seek' ? responses : [responses[1], responses[0]]
      expect(seekRes.status).toBe('fulfilled')
      expect(pauseRes.status).toBe('fulfilled')
      if (seekRes.status !== 'fulfilled' || pauseRes.status !== 'fulfilled') return
      expect(seekRes.value.statusCode).toBe(200)
      expect(seekRes.value.json()).toEqual({ ok: true, position_s: 0 })
      expect(pauseRes.value.statusCode).toBe(200)
      expect(pauseRes.value.json().state).toBe('paused')
      expect(fake.ipcErrors).toEqual([])

      // Final state is coherent: paused, at 0 or at the previous position.
      expect(getState().state).toBe('paused')
      expect(fake.mpv.paused).toBe(true)
      expect([0, PREVIOUS_POSITION_S]).toContain(fake.mpv.timePos)
      // Both orders leave mpv at the seek target: an absolute seek on a paused
      // mpv still moves it.
      expect(fake.mpv.timePos).toBe(0)
    })
  }
})

describe('playback serial queue — read-only getState', () => {
  beforeEach(async () => {
    initAudioOut('null')
    __resetVolumeStateForTests()
    await stopPlayback()
  })

  // spec: playback/read-only-operations-are-not-blocked-by-mutations
  it('getState returns the current snapshot at once while a startPlayback is still in flight', async () => {
    expect(getState().state).toBe('idle')

    // Hold the queue so the start cannot complete until we release it.
    let release!: () => void
    const gate = __playbackSerialForTests(() => new Promise<void>((r) => { release = r }))

    let startSettled = false
    const startP = startPlayback(STUB_REF).finally(() => { startSettled = true })

    // Give the start every chance to run if it were not serialised.
    for (let i = 0; i < 20; i++) await Promise.resolve()
    expect(startSettled).toBe(false)

    // getState() is synchronous: it hands back a plain snapshot, not a promise
    // waiting for the queued start.
    const snapshot = getState()
    expect(snapshot).not.toBeInstanceOf(Promise)
    expect(snapshot.state).toBe('idle')
    expect(startSettled).toBe(false)

    release()
    await gate
    await startP
    expect(getState().state).toBe('playing')
  })
})
