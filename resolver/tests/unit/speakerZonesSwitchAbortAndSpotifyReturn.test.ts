/**
 * speaker-zones: a failed AirPlay session start aborts a living-room switch,
 * and in-flight Spotify moves back to the kitchen without a librespot restart.
 *
 * PipeWire and the sidecar are test doubles injected through initZoneState, so
 * these run anywhere.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync, existsSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  initZoneState,
  setZone,
  handleSpotifyPlayerEvent,
  isSpotifyActive,
  getEffectiveZone,
  getZonePreference,
  __resetZoneStateForTests,
  type PipeWireController,
  type Zone,
} from '../../src/zone.js'
import type { AirplaySessionAction } from '../../src/airplaySidecar.js'

function makeController(): PipeWireController {
  return {
    listAvailableZones: vi.fn(async () => ['kitchen', 'living_room'] as Zone[]),
    isZoneReachable: vi.fn(async () => true),
    moveContentStreamsToZone: vi.fn(async () => {}),
  }
}

function movesOf(c: PipeWireController): Zone[] {
  return vi.mocked(c.moveContentStreamsToZone!).mock.calls.map(([z]) => z)
}

let dir: string
const statePathFor = () => join(dir, 'zone.json')

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'zone-abort-spotify-'))
  __resetZoneStateForTests()
})

afterEach(() => {
  __resetZoneStateForTests()
  rmSync(dir, { recursive: true, force: true })
})

describe('speaker-zones: switch abort and Spotify return', () => {
  // spec: speaker-zones/a-failed-session-start-aborts-the-switch
  it('a failed session start aborts the living-room switch and leaves content on the kitchen', async () => {
    const controller = makeController()
    const sessions: AirplaySessionAction[] = []
    const reroutes: (Zone | null)[] = []
    await initZoneState({
      controller,
      statePath: statePathFor(),
      // The sidecar cannot start the session (AirPlay handshake fails).
      airplaySession: async (a: AirplaySessionAction) => {
        sessions.push(a)
        if (a === 'start') throw new Error('airplay handshake failed')
      },
      rerouteContent: async () => { reroutes.push(getEffectiveZone()) },
      hasActiveContent: () => true,
    })
    expect(getEffectiveZone()).toBe('kitchen')

    // THEN the resolver does not report a successful switch.
    await expect(setZone('living_room')).rejects.toThrow('airplay handshake failed')
    expect(sessions).toEqual(['start'])

    // AND content stays on the kitchen zone: nothing rerouted or moved, the
    // effective zone and the persisted preference are unchanged.
    expect(reroutes).toEqual([])
    expect(movesOf(controller)).toEqual([])
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('kitchen')
    expect(existsSync(statePathFor())).toBe(false)
  })

  // spec: speaker-zones/switch-in-flight-spotify-back-to-the-kitchen
  it('in-flight Spotify on the living room moves back to the kitchen sink without a librespot restart', async () => {
    const controller = makeController()
    const sessions: AirplaySessionAction[] = []
    // rerouteContent is the mpv player respawn; nothing mpv is playing here.
    const reroute = vi.fn(async () => {})
    await initZoneState({
      controller,
      statePath: statePathFor(),
      airplaySession: async (a: AirplaySessionAction) => { sessions.push(a) },
      rerouteContent: reroute,
      hasActiveContent: () => false,
    })

    // WHEN Spotify is playing on the living_room zone via librespot.
    await handleSpotifyPlayerEvent('playing')
    expect((await setZone('living_room')).ok).toBe(true)
    expect(getEffectiveZone()).toBe('living_room')
    expect(isSpotifyActive()).toBe(true)
    vi.mocked(controller.moveContentStreamsToZone!).mockClear()
    sessions.length = 0

    // AND the user says "set the speaker to the kitchen".
    const result = await setZone('kitchen')

    // THEN the librespot content node is moved onto the kitchen (XVF) sink.
    expect(movesOf(controller)).toEqual(['kitchen'])
    // AND librespot is not restarted: the Spotify stream is still the live one
    // (no stop, no fresh 'playing'), and only the pulse move relocated it.
    expect(isSpotifyActive()).toBe(true)
    // AND the active zone is now kitchen.
    expect(result).toEqual({ ok: true, zone: 'kitchen' })
    expect(getEffectiveZone()).toBe('kitchen')
    expect(getZonePreference()).toBe('kitchen')
    expect(JSON.parse(readFileSync(statePathFor(), 'utf8'))).toEqual({ zone: 'kitchen' })
    // Leaving the living room with content up tears the session down.
    expect(sessions).toEqual(['stop'])
  })
})
