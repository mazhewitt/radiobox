/**
 * Unit tests for the speaker-zone state module (pipewire-airplay-zones, task 4.6).
 *
 * PipeWire is mocked via the PipeWireController interface so these run anywhere.
 * Covers: set/get round-trip, persistence across restart, default-on-first-boot,
 * preferred-sink-absent fallback, unreachable-Onkyo failure, and mid-stream
 * disconnect fallback.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync, existsSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  initZoneState,
  setZone,
  fallbackToKitchen,
  routePlaybackToActiveZone,
  endLivingRoomSessionForStop,
  pollLivingRoomReachability,
  getZoneInfo,
  getEffectiveZone,
  getZonePreference,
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
} = {}): PipeWireController & { moves: Zone[] } {
  const available = opts.available ?? ['kitchen', 'living_room']
  const reachable = { kitchen: true, living_room: true, ...opts.reachable }
  const moves: Zone[] = []
  return {
    moves,
    listAvailableZones: vi.fn(async () => available),
    isZoneReachable: vi.fn(async (z: Zone) => reachable[z] ?? false),
    moveContentToZone: vi.fn(async (z: Zone) => { moves.push(z) }),
  }
}

let dir: string
const statePathFor = () => join(dir, 'zone.json')

// Spy standing in for the real sidecar /session driver, injected into every
// initZoneState below so the AirPlay session lifecycle is observable and no test
// touches the network. Records the start/stop actions the zone logic fires.
const sessions: AirplaySessionAction[] = []
const recordSession = vi.fn(async (a: AirplaySessionAction) => { sessions.push(a) })
async function initZone(opts: Parameters<typeof initZoneState>[0]) {
  return initZoneState({ airplaySession: recordSession, ...opts })
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'zone-test-'))
  __resetZoneStateForTests()
  sessions.length = 0
  recordSession.mockClear()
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
  it('defaults to kitchen when no state file exists and the kitchen sink is present', async () => {
    await initZone({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('kitchen')
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZoneInfo()).toEqual({ zone: 'kitchen', preference: 'kitchen', active: true })
  })
})

describe('set/get round-trip + persistence', () => {
  it('setZone(living_room) moves content, persists, and reports the new zone', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: true, zone: 'living_room' })
    expect(c.moves).toEqual(['living_room'])
    expect(sessions).toEqual(['start']) // powered on + switched to AirPlay
    expect(getEffectiveZone()).toBe('living_room')
    expect(existsSync(statePathFor())).toBe(true)
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'living_room' })
  })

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

describe('routePlaybackToActiveZone (the play path drives the session)', () => {
  it('starts the AirPlay session and retargets when content lands on living_room (UTM: no kitchen)', async () => {
    // UTM shape: only the living_room sink exists, so a plain play must bring up
    // the session itself — nothing switched it. (Regression: plain play was silent.)
    const c = makeController({ available: ['living_room'] })
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getEffectiveZone()).toBe('living_room')

    await routePlaybackToActiveZone()

    expect(sessions).toEqual(['start'])
    expect(c.moves).toEqual(['living_room'])
  })

  it('re-discovers a null effective zone (startup race vs the sidecar mDNS warm-up)', async () => {
    // Startup latched effective=null because the sidecar was briefly unreachable.
    const c = makeController({ available: ['living_room'], reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getEffectiveZone()).toBeNull()

    // Sidecar is now reachable; the play path must heal the zone and start the session.
    ;(c.isZoneReachable as ReturnType<typeof vi.fn>).mockResolvedValue(true)
    await routePlaybackToActiveZone()

    expect(getEffectiveZone()).toBe('living_room')
    expect(sessions).toEqual(['start'])
  })

  it('does NOT start a session for kitchen content, and never persists the preference', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() }) // effective kitchen
    await routePlaybackToActiveZone()
    expect(sessions).toEqual([])
    expect(c.moves).toEqual(['kitchen'])
    // play-path routing must not write a preference file (it's not a user switch)
    expect(existsSync(statePathFor())).toBe(false)
  })

  it('leaves content on the default sink when the Onkyo is unreachable (no session, no throw)', async () => {
    const c = makeController({ available: ['living_room'], reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })
    await expect(routePlaybackToActiveZone()).resolves.toBeUndefined()
    expect(sessions).toEqual([])
  })
})

describe('endLivingRoomSessionForStop (stop tears the session down)', () => {
  it('stops the session when content was on the living room', async () => {
    const c = makeController({ available: ['living_room'] })
    await initZone({ controller: c, statePath: statePathFor() })
    await routePlaybackToActiveZone() // effective living_room, session started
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

  it('reports no active sink when PipeWire is unavailable', async () => {
    const c = makeController()
    vi.mocked(c.listAvailableZones).mockRejectedValueOnce(new Error('no socket'))
    await initZone({ controller: c, statePath: statePathFor() })
    expect(getZoneInfo()).toEqual({ zone: null, preference: 'kitchen', active: false })
  })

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
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')

    const res = await setZone('kitchen')
    expect(res).toEqual({ ok: true, zone: 'kitchen' })
    expect(c.moves).toEqual(['living_room', 'kitchen'])
    expect(sessions).toEqual(['start', 'stop']) // session torn down leaving the room
    expect(getEffectiveZone()).toBe('kitchen')
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'kitchen' })
  })
})

describe('unreachable living room', () => {
  it('fails the switch without moving content or changing the preference', async () => {
    const c = makeController({ reachable: { living_room: false } })
    await initZone({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: false, zone: 'kitchen', reason: 'unreachable' })
    expect(c.moves).toEqual([])                 // content not moved
    expect(sessions).toEqual([])                // never powered the Onkyo on
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('kitchen') // not persisted to living_room
  })
})

describe('mid-stream disconnect fallback', () => {
  it('moves content back to the kitchen but keeps the living_room preference', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    expect(getEffectiveZone()).toBe('living_room')

    await fallbackToKitchen()
    expect(c.moves).toEqual(['living_room', 'kitchen'])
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
    expect(c.moves).toContain('kitchen')
    expect(sessions).toContain('stop')              // session torn down on the drop
  })

  it('is a no-op while still reachable, and when content is on the kitchen', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    c.moves.length = 0

    await pollLivingRoomReachability()        // still reachable
    expect(getEffectiveZone()).toBe('living_room')
    expect(c.moves).toEqual([])

    await setZone('kitchen')
    c.moves.length = 0
    vi.mocked(c.isZoneReachable).mockResolvedValue(false)
    await pollLivingRoomReachability()        // effective is kitchen → no work
    expect(c.moves).toEqual([])
  })
})

describe('AirPlay session lifecycle ordering', () => {
  it('starts the session BEFORE retargeting in, and stops it AFTER retargeting out', async () => {
    // Shared timeline so we can assert the interleave of session vs. retarget.
    const events: string[] = []
    const c = makeController()
    vi.mocked(c.moveContentToZone).mockImplementation(async (z: Zone) => {
      c.moves.push(z)
      events.push(`move:${z}`)
    })
    recordSession.mockImplementation(async (a: AirplaySessionAction) => {
      sessions.push(a)
      events.push(`session:${a}`)
    })
    await initZone({ controller: c, statePath: statePathFor() })

    await setZone('living_room')
    await setZone('kitchen')

    expect(events).toEqual([
      'session:start',   // power on + switch to AirPlay first…
      'move:living_room', // …then feed the FIFO
      'move:kitchen',    // move audio off the living room first…
      'session:stop',    // …then restore input + power off
    ])
  })

  it('does not start or stop the session when only the kitchen is involved', async () => {
    const c = makeController()
    await initZone({ controller: c, statePath: statePathFor() })
    await setZone('kitchen') // already kitchen — a no-op for the receiver
    expect(sessions).toEqual([])
  })
})
