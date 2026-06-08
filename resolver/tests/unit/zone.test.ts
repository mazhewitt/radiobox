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
  pollLivingRoomReachability,
  getZoneInfo,
  getEffectiveZone,
  getZonePreference,
  isZone,
  __resetZoneStateForTests,
  type PipeWireController,
  type Zone,
} from '../../src/zone.js'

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

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'zone-test-'))
  __resetZoneStateForTests()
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
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('kitchen')
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZoneInfo()).toEqual({ zone: 'kitchen', preference: 'kitchen', active: true })
  })
})

describe('set/get round-trip + persistence', () => {
  it('setZone(living_room) moves content, persists, and reports the new zone', async () => {
    const c = makeController()
    await initZoneState({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: true, zone: 'living_room' })
    expect(c.moves).toEqual(['living_room'])
    expect(getEffectiveZone()).toBe('living_room')
    expect(existsSync(statePathFor())).toBe(true)
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'living_room' })
  })

  it('restores the persisted zone across a restart', async () => {
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room')

    // Simulate a fresh process: reset module state, re-init from the same file.
    __resetZoneStateForTests()
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('living_room')
    expect(getEffectiveZone()).toBe('living_room')
  })
})

describe('startup sink discovery', () => {
  it('falls to an available sink when the preferred sink is absent (UTM: no kitchen)', async () => {
    // Persist a kitchen preference, then restart on a host with only living_room.
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    expect(getZonePreference()).toBe('kitchen')

    __resetZoneStateForTests()
    await initZoneState({
      controller: makeController({ available: ['living_room'] }),
      statePath: statePathFor(),
    })
    expect(getEffectiveZone()).toBe('living_room') // effective falls to the only sink
    expect(getZonePreference()).toBe('kitchen')     // preference untouched
  })

  it('reports no active sink when PipeWire is unavailable', async () => {
    const c = makeController()
    vi.mocked(c.listAvailableZones).mockRejectedValueOnce(new Error('no socket'))
    await initZoneState({ controller: c, statePath: statePathFor() })
    expect(getZoneInfo()).toEqual({ zone: null, preference: 'kitchen', active: false })
  })

  it('boot with persisted living_room while the Onkyo is off falls to kitchen, keeps preference', async () => {
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room') // persist living_room

    __resetZoneStateForTests()
    await initZoneState({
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
    await initZoneState({ controller: makeController(), statePath: statePathFor() })
    await setZone('living_room')

    // ...then restart in non-pipewire mode (controller=null, e.g. alsa output).
    __resetZoneStateForTests()
    await initZoneState({ controller: null, statePath: statePathFor() })
    expect(getEffectiveZone()).toBe('kitchen')      // never the wpctl/RAOP path
    expect(getZonePreference()).toBe('living_room')  // preference preserved
  })
})

describe('switch back to the kitchen', () => {
  it('moves content to kitchen, persists, and updates the effective zone', async () => {
    const c = makeController()
    await initZoneState({ controller: c, statePath: statePathFor() })
    await setZone('living_room')

    const res = await setZone('kitchen')
    expect(res).toEqual({ ok: true, zone: 'kitchen' })
    expect(c.moves).toEqual(['living_room', 'kitchen'])
    expect(getEffectiveZone()).toBe('kitchen')
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'kitchen' })
  })
})

describe('unreachable living room', () => {
  it('fails the switch without moving content or changing the preference', async () => {
    const c = makeController({ reachable: { living_room: false } })
    await initZoneState({ controller: c, statePath: statePathFor() })

    const res = await setZone('living_room')
    expect(res).toEqual({ ok: false, zone: 'kitchen', reason: 'unreachable' })
    expect(c.moves).toEqual([])                 // content not moved
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('kitchen') // not persisted to living_room
  })
})

describe('mid-stream disconnect fallback', () => {
  it('moves content back to the kitchen but keeps the living_room preference', async () => {
    const c = makeController()
    await initZoneState({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    expect(getEffectiveZone()).toBe('living_room')

    await fallbackToKitchen()
    expect(c.moves).toEqual(['living_room', 'kitchen'])
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('living_room') // returns there once reachable
  })
})

describe('reachability monitor tick (pollLivingRoomReachability)', () => {
  it('falls content back to the kitchen when the living room goes unreachable', async () => {
    const c = makeController()
    await initZoneState({ controller: c, statePath: statePathFor() })
    await setZone('living_room')
    expect(getEffectiveZone()).toBe('living_room')

    // Onkyo drops mid-stream.
    vi.mocked(c.isZoneReachable).mockResolvedValue(false)
    await pollLivingRoomReachability()

    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('living_room') // preference preserved
    expect(c.moves).toContain('kitchen')
  })

  it('is a no-op while still reachable, and when content is on the kitchen', async () => {
    const c = makeController()
    await initZoneState({ controller: c, statePath: statePathFor() })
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
