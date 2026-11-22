/**
 * Unit tests for the speaker-zone state module (pipewire-airplay-zones, task 4.6).
 *
 * PipeWire is mocked via the PipeWireController interface so these run anywhere.
 * Covers: set/get round-trip, persistence across restart, default-on-first-boot,
 * preferred-sink-absent fallback, unreachable-Onkyo failure, and mid-stream
 * disconnect fallback.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync, existsSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  initZoneState,
  setZone,
  fallbackToKitchen,
  prepareZoneForPlayback,
  endLivingRoomSessionForStop,
  pollLivingRoomReachability,
  handleSpotifyPlayerEvent,
  isSpotifyActive,
  getZoneInfo,
  getEffectiveZone,
  getZonePreference,
  activePlaybackSink,
  isZone,
  __resetZoneStateForTests,
  type PipeWireController,
  type Zone,
} from '../../src/zone.js'
import type { AirplaySessionAction } from '../../src/airplaySidecar.js'

// A configurable in-memory controller standing in for PipeWire.
function makeController(opts: {
  available?: Zone[]
  reachable?: Partial<Record<Zone, boolean>>
} = {}): PipeWireController {
  const available = opts.available ?? ['kitchen', 'living_room']
  const reachable = { kitchen: true, living_room: true, ...opts.reachable }
  return {
    listAvailableZones: vi.fn(async () => available),
    isZoneReachable: vi.fn(async (z: Zone) => reachable[z] ?? false),
    moveContentStreamsToZone: vi.fn(async () => {}),
  }
}

// The zones pulse-content streams (librespot) were moved to, in order.
function movesOf(c: PipeWireController): Zone[] {
  return vi.mocked(c.moveContentStreamsToZone!).mock.calls.map(([z]) => z)
}

let dir: string
const statePathFor = () => join(dir, 'zone.json')

// Spy standing in for the real sidecar /session driver, injected into every
// initZoneState below so the AirPlay session lifecycle is observable and no test
// touches the network. Records the start/stop actions the zone logic fires.
const sessions: AirplaySessionAction[] = []
const recordSession = vi.fn(async (a: AirplaySessionAction) => { sessions.push(a) })
// Content routing on a switch/fallback is a player respawn on the active zone's
// sink (the injected rerouteContent). The spy records WHICH zone content landed
// on by reading the effective zone the respawn would target — exactly what the
// removed controller.moveContentToZone(zone) used to record.
const reroutes: (Zone | null)[] = []
const recordReroute = vi.fn(async () => { reroutes.push(getEffectiveZone()) })
// Whether content is up (playing/paused) during the scenario. A zone switch only
// opens/closes the AirPlay session when content is actually feeding the FIFO —
// an idle session streams silence, goes stale, and the forced re-attach at play
// time trips the Onkyo's session lockout (~5 min of silence, seen live
// 2026-06-11). Tests that switch mid-playback set this true.
let playing = false
async function initZone(opts: Parameters<typeof initZoneState>[0]) {
  return initZoneState({
    airplaySession: recordSession,
    rerouteContent: recordReroute,
    hasActiveContent: () => playing,
    ...opts,
  })
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'zone-test-'))
  __resetZoneStateForTests()
  sessions.length = 0
  reroutes.length = 0
  playing = false
  recordSession.mockClear()
  recordReroute.mockClear()
})
afterEach(() => {
  rmSync(dir, { recursive: true, force: true })
  vi.clearAllMocks()
})

describe('isZone', () => {
  it('accepts the two zones and rejects anything else', () => {
    expect(isZone('kitchen')).toBe(true)
    expect(isZone('living_room')).toBe(true)
    expect(isZone('bedroom')).toBe(false)
    expect(isZone(undefined)).toBe(false)
  })
})

describe('first boot default', () => {
  // spec: speaker-zones/first-boot-defaults-to-kitchen
  it('defaults to kitchen when no state file exists and the kitchen sink is present', async () => {
    await initZone({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('kitchen')
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZoneInfo()).toEqual({ zone: 'kitchen', preference: 'kitchen', active: true })
  })
})

describe('set/get round-trip + persistence', () => {
  // spec: speaker-zones/post-sets-and-returns-the-new-zone
  it('setZone(living_room) moves content, persists, and reports the new zone', async () => {
    const c = makeController()
    playing = true // content is up → the switch must bring the session with it
    await initZone({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: true, zone: 'living_room' })
    expect(reroutes).toEqual(['living_room']) // content respawned on the living_room sink
    expect(sessions).toEqual(['start']) // powered on + switched to AirPlay
    expect(getEffectiveZone()).toBe('living_room')
    expect(existsSync(statePathFor())).toBe(true)
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'living_room' })
  })

  // spec: speaker-zones/zone-survives-a-resolver-restart
  it('restores the persisted zone across a restart', async () => {
    await initZone({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room')

    // Simulate a fresh process: reset module state, re-init from the same file.
    __resetZoneStateForTests()
    await initZone({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('living_room')
    expect(getEffectiveZone()).toBe('living_room')
  })
})

describe('prepareZoneForPlayback (the play path drives the session)', () => {
  it('starts the AirPlay session and targets living_room when content lands there (UTM: no kitchen)', async () => {
    // UTM shape: only the living_room sink exists, so a plain play must bring up
    // the session itself — nothing switched it. (Regression: plain play was silent.)
    const c = makeController({ available: ['living_room'] })
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getEffectiveZone()).toBe('living_room')

    await prepareZoneForPlayback()

    expect(sessions).toEqual(['start'])
    // The play path does NOT respawn content (mpv launches fresh on the sink);
    // it just selects the sink the spawn will target.
    expect(reroutes).toEqual([])
    expect(activePlaybackSink()).toBe('living_room')
  })

  it('re-discovers a null effective zone (startup race vs the sidecar mDNS warm-up)', async () => {
    // Startup latched effective=null because the sidecar was briefly unreachable.
    const c = makeController({ available: ['living_room'], reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getEffectiveZone()).toBeNull()

    // Sidecar is now reachable; the play path must heal the zone and start the session.
    ;(c.isZoneReachable as ReturnType<typeof vi.fn>).mockResolvedValue(true)
    await prepareZoneForPlayback()

    expect(getEffectiveZone()).toBe('living_room')
    expect(sessions).toEqual(['start'])
  })

  it('does NOT start a session for kitchen content, and never persists the preference', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // effective kitchen
    await prepareZoneForPlayback()
    expect(sessions).toEqual([])
    expect(activePlaybackSink()).toBe('kitchen')
    // play-path routing must not write a preference file (it's not a user switch)
    expect(existsSync(statePathFor())).toBe(false)
  })

  it('falls content to the kitchen when the Onkyo is unreachable (no session, no throw)', async () => {
    const c = makeController({ available: ['living_room'], reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })
    await expect(prepareZoneForPlayback()).resolves.toBeUndefined()
    expect(sessions).toEqual([])
  })
})

describe('endLivingRoomSessionForStop (stop tears the session down)', () => {
  it('stops the session when content was on the living room', async () => {
    const c = makeController({ available: ['living_room'] })
    await initZone({ controller: c, statePath: statePathFor() })
    await prepareZoneForPlayback() // effective living_room, session started
    sessions.length = 0
    await endLivingRoomSessionForStop()
    expect(sessions).toEqual(['stop'])
  })

  it('is a no-op on the kitchen zone', async () => {
    await initZone({ controller: makeController(), statePath: statePathFor() })
    await endLivingRoomSessionForStop()
    expect(sessions).toEqual([])
  })
})

describe('startup sink discovery', () => {
  // spec: speaker-zones/preferred-sink-absent-falls-to-an-available-sink-utm
  it('falls to an available sink when the preferred sink is absent (UTM: no kitchen)', async () => {
    // Persist a kitchen preference, then restart on a host with only living_room.
    await initZone({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('kitchen')

    __resetZoneStateForTests()
    await initZone({
      controller: makeController({ available: ['living_room'] }),
      statePath: statePathFor(),
    })
    expect(getEffectiveZone()).toBe('living_room') // effective falls to the only sink
    expect(getZonePreference()).toBe('kitchen')     // preference untouched
  })

  // spec: speaker-zones/zone-query-when-pipewire-is-unavailable
  it('reports no active sink when PipeWire is unavailable', async () => {
    const c = makeController()
    vi.mocked(c.listAvailableZones).mockRejectedValueOnce(new Error('no socket'))
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getZoneInfo()).toEqual({ zone: null, preference: 'kitchen', active: false })
  })

  // spec: speaker-zones/boot-with-persisted-living-room-while-the-onkyo-is-off
  it('boot with persisted living_room while the Onkyo is off falls to kitchen, keeps preference', async () => {
    await initZone({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room') // persist living_room

    __resetZoneStateForTests()
    await initZone({
      // living_room sink present in the graph but not reachable (receiver off)
      controller: makeController({ reachable: { living_room: false } }),
      statePath: statePathFor(),
    })
    expect(getEffectiveZone()).toBe('kitchen')   // content does not start on a dead sink
    expect(getZonePreference()).toBe('living_room') // preference preserved
  })
})

describe('no PipeWire controller (non-pipewire host)', () => {
  it('clamps the effective zone to kitchen even with a persisted living_room preference', async () => {
    // Persist living_room via a pipewire-mode run...
    await initZone({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room')

    // ...then restart in non-pipewire mode (controller=null, e.g. alsa output).
    __resetZoneStateForTests()
    await initZone({ controller: null, statePath: statePathFor() })
    expect(getEffectiveZone()).toBe('kitchen')      // never the wpctl/RAOP path
    expect(getZonePreference()).toBe('living_room')  // preference preserved
  })
})

describe('switch back to the kitchen', () => {
  it('moves content to kitchen, persists, and updates the effective zone', async () => {
    const c = makeController()
    playing = true // content is up throughout the round-trip
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')

    const res = await setZone('kitchen')
    expect(res).toEqual({ ok: true, zone: 'kitchen' })
    expect(reroutes).toEqual(['living_room', 'kitchen'])
    expect(sessions).toEqual(['start', 'stop']) // session torn down leaving the room
    expect(getEffectiveZone()).toBe('kitchen')
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'kitchen' })
  })
})

describe('unreachable living room', () => {
  // spec: speaker-zones/switch-to-living-room-fails-when-the-onkyo-is-unreachable
  it('fails the switch without moving content or changing the preference', async () => {
    const c = makeController({ reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: false, zone: 'kitchen', reason: 'unreachable' })
    expect(reroutes).toEqual([])                // content not moved
    expect(sessions).toEqual([])                // never powered the Onkyo on
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('kitchen') // not persisted to living_room
  })
})

describe('mid-stream disconnect fallback', () => {
  it('moves content back to the kitchen but keeps the living_room preference', async () => {
    const c = makeController()
    playing = true // mid-STREAM by definition: content is up when the drop hits
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    expect(getEffectiveZone()).toBe('living_room')

    await fallbackToKitchen()
    expect(reroutes).toEqual(['living_room', 'kitchen'])
    expect(sessions).toEqual(['start', 'stop']) // session torn down on the drop
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('living_room') // returns there once reachable
  })
})

describe('reachability monitor tick (pollLivingRoomReachability)', () => {
  it('falls content back to the kitchen when the living room goes unreachable', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    expect(getEffectiveZone()).toBe('living_room')

    // Onkyo drops mid-stream.
    vi.mocked(c.isZoneReachable).mockResolvedValue(false)
    await pollLivingRoomReachability()

    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('living_room') // preference preserved
    expect(reroutes).toContain('kitchen')
    expect(sessions).toContain('stop')              // session torn down on the drop
  })

  it('is a no-op while still reachable, and when content is on the kitchen', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    reroutes.length = 0

    await pollLivingRoomReachability()        // still reachable
    expect(getEffectiveZone()).toBe('living_room')
    expect(reroutes).toEqual([])

    await setZone('kitchen')
    reroutes.length = 0
    vi.mocked(c.isZoneReachable).mockResolvedValue(false)
    await pollLivingRoomReachability()        // effective is kitchen → no work
    expect(reroutes).toEqual([])
  })
})

describe('Spotify content parity (task 4.13)', () => {
  // librespot is a pulse client: its stream lands on the default sink (kitchen)
  // and — unlike mpv — cannot be respawned-pinned (a restart drops the Connect
  // session). The proven move is the pulse-native one (pactl move-sink-input,
  // controller.moveContentStreamsToZone); the session lifecycle is driven by
  // librespot --onevent player events forwarded to handleSpotifyPlayerEvent.

  it('a zone switch moves pulse content streams to the target sink (both directions)', async () => {
    const c = makeController()
    playing = true
    await initZone({ controller: c, statePath: statePathFor() })

    await setZone('living_room')
    expect(movesOf(c)).toEqual(['living_room'])
    await setZone('kitchen')
    expect(movesOf(c)).toEqual(['living_room', 'kitchen'])
  })

  it('fallbackToKitchen moves pulse streams back to the kitchen', async () => {
    const c = makeController()
    playing = true
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')

    await fallbackToKitchen()
    expect(movesOf(c)).toEqual(['living_room', 'kitchen'])
  })

  it('a spotify "playing" event opens the living-room session and moves the stream there', async () => {
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // mpv idle

    await handleSpotifyPlayerEvent('playing')

    expect(isSpotifyActive()).toBe(true)
    expect(sessions).toEqual(['start']) // the play opens the one real session
    // the fresh librespot stream defaulted to kitchen — it must be moved
    expect(movesOf(c)).toContain('living_room')
  })

  it('a spotify "playing" event on the kitchen zone opens no session but still routes the stream', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // preference kitchen

    await handleSpotifyPlayerEvent('playing')

    expect(sessions).toEqual([])
    expect(movesOf(c)).toEqual(['kitchen'])
  })

  it('spotify "stopped" tears the session down when nothing else is playing', async () => {
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await handleSpotifyPlayerEvent('playing')
    sessions.length = 0

    await handleSpotifyPlayerEvent('stopped')

    expect(isSpotifyActive()).toBe(false)
    expect(sessions).toEqual(['stop'])
  })

  it('spotify "paused" defers the teardown — a quick resume is seamless', async () => {
    // An immediate teardown turned every pause (incl. wake-window pauses)
    // into a ~30 s cold session rebuild on the Onkyo (observed live
    // 2026-06-11). The grace keeps the session up briefly; resume cancels it.
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor(), spotifyPauseGraceMs: 5000 })
    await handleSpotifyPlayerEvent('playing')
    sessions.length = 0

    await handleSpotifyPlayerEvent('paused')
    expect(sessions).toEqual([]) // teardown deferred, not immediate

    await handleSpotifyPlayerEvent('playing') // resume within the grace
    await new Promise(r => setTimeout(r, 20))
    expect(sessions).not.toContain('stop') // the deferred teardown was cancelled
  })

  it('spotify pause past the grace tears the session down (no idle silence session)', async () => {
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor(), spotifyPauseGraceMs: 10 })
    await handleSpotifyPlayerEvent('playing')
    sessions.length = 0

    await handleSpotifyPlayerEvent('paused')
    await new Promise(r => setTimeout(r, 60))
    expect(sessions).toEqual(['stop'])
  })

  it('spotify "stopped" keeps the session while mpv content is still up', async () => {
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    playing = true // mpv content up throughout
    await initZone({ controller: c, statePath: statePathFor() })
    await handleSpotifyPlayerEvent('playing')
    sessions.length = 0

    await handleSpotifyPlayerEvent('stopped')
    expect(sessions).toEqual([]) // mpv still owns the session
  })

  it('an mpv stop keeps the session while spotify is still active', async () => {
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await handleSpotifyPlayerEvent('playing')
    sessions.length = 0

    await endLivingRoomSessionForStop() // the mpv stop path
    expect(sessions).toEqual([]) // spotify still owns the session
  })

  it('a zone switch while ONLY spotify plays drives the session lifecycle', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // kitchen, mpv idle
    await handleSpotifyPlayerEvent('playing') // kitchen → no session yet

    await setZone('living_room')
    expect(sessions).toEqual(['start']) // spotify counts as active content

    await setZone('kitchen')
    expect(sessions).toEqual(['start', 'stop'])
  })
})

describe('sidecar boot grace (task 4.12)', () => {
  // The boot race: a /play arriving while the airplay sidecar is still coming up
  // saw its probe fail, demoted content to the kitchen, and STAYED there until a
  // manual re-switch (observed live on UTM 2026-06-10). The concrete controller
  // now THROWS when the sidecar itself isn't answering (unknown ≠ unreachable);
  // the play path retries through that window and re-honours a living_room
  // preference once it gets an authoritative answer.
  const persistLivingRoomPreference = () =>
    writeFileSync(statePathFor(), JSON.stringify({ zone: 'living_room' }))

  it('a play retries while the sidecar is booting instead of falling back to kitchen', async () => {
    persistLivingRoomPreference()
    const c = makeController()
    let livingRoomProbes = 0
    vi.mocked(c.isZoneReachable).mockImplementation(async (z: Zone) => {
      if (z === 'kitchen') return true
      livingRoomProbes++
      if (livingRoomProbes <= 2) throw new Error('sidecar not answering') // boot window
      return true
    })
    await initZone({
      controller: c,
      statePath: statePathFor(),
      sidecarGrace: { attempts: 5, delayMs: 1 },
    })
    expect(getEffectiveZone()).toBe('kitchen') // boot demoted (probe 1 threw)

    await prepareZoneForPlayback()

    expect(getEffectiveZone()).toBe('living_room') // healed through the grace window
    expect(sessions).toEqual(['start'])
    expect(livingRoomProbes).toBe(3)
  })

  it('an authoritative "Onkyo unreachable" falls back immediately — no retry', async () => {
    persistLivingRoomPreference()
    const c = makeController({ reachable: { living_room: false } }) // sidecar UP, Onkyo off
    await initZone({
      controller: c,
      statePath: statePathFor(),
      sidecarGrace: { attempts: 5, delayMs: 1 },
    })
    vi.mocked(c.isZoneReachable).mockClear()

    await prepareZoneForPlayback()

    expect(getEffectiveZone()).toBe('kitchen')
    expect(sessions).toEqual([])
    // exactly one probe: an authoritative answer is never retried
    expect(vi.mocked(c.isZoneReachable).mock.calls.filter(([z]) => z === 'living_room')).toHaveLength(1)
  })

  it('grace exhausted (sidecar stays down) → content falls to the kitchen, play never throws', async () => {
    persistLivingRoomPreference()
    const c = makeController()
    vi.mocked(c.isZoneReachable).mockImplementation(async (z: Zone) => {
      if (z === 'kitchen') return true
      throw new Error('sidecar not answering')
    })
    await initZone({
      controller: c,
      statePath: statePathFor(),
      sidecarGrace: { attempts: 2, delayMs: 1 },
    })
    vi.mocked(c.isZoneReachable).mockClear()

    await expect(prepareZoneForPlayback()).resolves.toBeUndefined()

    expect(getEffectiveZone()).toBe('kitchen')
    expect(sessions).toEqual([])
    expect(vi.mocked(c.isZoneReachable).mock.calls.filter(([z]) => z === 'living_room')).toHaveLength(2)
  })

  it('a play returns content to a living_room preference once the receiver is back', async () => {
    // fallbackToKitchen's contract: the preference survives the fallback "so the
    // user returns to the living room once the receiver is back". The play path
    // is where that return happens.
    persistLivingRoomPreference()
    const c = makeController({ reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getEffectiveZone()).toBe('kitchen') // receiver was off at boot

    vi.mocked(c.isZoneReachable).mockResolvedValue(true) // receiver is back
    await prepareZoneForPlayback()

    expect(getEffectiveZone()).toBe('living_room')
    expect(sessions).toEqual(['start'])
    expect(getZonePreference()).toBe('living_room')
  })
})

describe('AirPlay session lifecycle ordering', () => {
  it('starts the session BEFORE rerouting in, and stops it AFTER rerouting out', async () => {
    // Shared timeline so we can assert the interleave of session vs. reroute. The
    // reroute records the effective zone it would respawn content onto.
    const events: string[] = []
    const c = makeController()
    playing = true // the ordering contract only applies while content is up
    recordReroute.mockImplementation(async () => {
      events.push(`reroute:${getEffectiveZone()}`)
    })
    recordSession.mockImplementation(async (a: AirplaySessionAction) => {
      sessions.push(a)
      events.push(`session:${a}`)
    })
    await initZone({ controller: c, statePath: statePathFor() })

    await setZone('living_room')
    await setZone('kitchen')

    expect(events).toEqual([
      'session:start',        // power on + switch to AirPlay first…
      'reroute:living_room',  // …then respawn content on the living_room sink
      'reroute:kitchen',      // move audio off the living room first…
      'session:stop',         // …then restore input + power off
    ])
  })

  it('does NOT open an AirPlay session on a switch with nothing playing', async () => {
    // An idle session streams silence, latches stale, and the forced re-attach
    // at play time provokes the Onkyo's session lockout (~5 min silent, observed
    // live 2026-06-11). The switch persists the preference and speaks off the
    // reachability check alone; prepareZoneForPlayback opens the one real
    // session at play time, with audio right behind it.
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // playing=false

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: true, zone: 'living_room' })
    expect(sessions).toEqual([]) // no idle session
    expect(getZonePreference()).toBe('living_room') // still persisted

    // Leaving again: there is no session to tear down either.
    await setZone('kitchen')
    expect(sessions).toEqual([])
  })

  it('the play after an idle switch opens the session (prepareZoneForPlayback)', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room') // nothing playing → no session yet

    await prepareZoneForPlayback()
    expect(sessions).toEqual(['start']) // session opens with audio right behind it
  })

  it('does not start or stop the session when only the kitchen is involved', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('kitchen') // already kitchen — a no-op for the receiver
    expect(sessions).toEqual([])
  })
})
