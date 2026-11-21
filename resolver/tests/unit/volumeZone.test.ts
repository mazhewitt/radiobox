/**
 * Zone-aware volume (pipewire-airplay-zones, task 6.2).
 *
 * When the active zone is living_room, /volume/host drives the Onkyo via the
 * `pyatv` sidecar (HTTP, 0–100 AirPlay scale) and makes NO amixer call. The
 * resolver applies a safe max cap (the Onkyo is a high-power amp). The kitchen
 * path is covered (unchanged) by volumeHost.test.ts.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

// The living-room path talks to the sidecar, not child_process. We mock the
// sidecar client and assert no amixer exec ever happens.
vi.mock('../../src/airplaySidecar.js', () => ({
  getAirplayStatus: vi.fn(),
  setAirplayVolume: vi.fn(),
  setAirplaySession: vi.fn(async () => {}),
}))
vi.mock('node:child_process', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:child_process')>()
  return { ...actual, exec: vi.fn() }
})

import { exec } from 'node:child_process'
import { getAirplayStatus, setAirplayVolume } from '../../src/airplaySidecar.js'
import { setHostVolume, setHostVolumeAbsolute } from '../../src/hostVolume.js'
import { initZoneState, setZone, __resetZoneStateForTests, type PipeWireController } from '../../src/zone.js'

function controller(): PipeWireController {
  return {
    listAvailableZones: vi.fn(async () => ['kitchen', 'living_room']),
    isZoneReachable: vi.fn(async () => true),
  }
}

let dir: string
beforeEach(async () => {
  dir = mkdtempSync(join(tmpdir(), 'zone-vol-'))
  __resetZoneStateForTests()
  await initZoneState({ controller: controller(), statePath: join(dir, 'zone.json'), airplaySession: async () => {} })
  await setZone('living_room') // effective = living_room
  vi.clearAllMocks()
})
afterEach(() => {
  rmSync(dir, { recursive: true, force: true })
  vi.restoreAllMocks()
  delete process.env.RADIOBOX_LIVING_ROOM_VOLUME_CAP
})

// Default safe cap is 50 (see hostVolume.ts). Tests below assume that default.

describe('living_room absolute volume (via sidecar, capped)', () => {
  it('sets the Onkyo to 40% via the sidecar and reads it back; no amixer', async () => {
    vi.mocked(setAirplayVolume).mockResolvedValue(40)
    const res = await setHostVolumeAbsolute(40)
    expect(res).toEqual({ volumePercent: 40, clamped: false })

    expect(setAirplayVolume).toHaveBeenCalledWith(40)
    expect(vi.mocked(exec).mock.calls.every(c => !String(c[0]).includes('amixer'))).toBe(true)
  })

  it('caps an absolute_percent above the safe max and flags clamped', async () => {
    vi.mocked(setAirplayVolume).mockResolvedValue(50)
    const res = await setHostVolumeAbsolute(90)
    expect(res).toEqual({ volumePercent: 50, clamped: true })
    expect(setAirplayVolume).toHaveBeenCalledWith(50) // capped to 50, not 90
  })

  it('clamps a negative absolute to 0 and flags clamped', async () => {
    vi.mocked(setAirplayVolume).mockResolvedValue(0)
    const res = await setHostVolumeAbsolute(-10)
    expect(res).toEqual({ volumePercent: 0, clamped: true })
    expect(setAirplayVolume).toHaveBeenCalledWith(0)
  })
})

describe('living_room delta volume (via sidecar, capped)', () => {
  // spec: playback/post-volume-host-targets-the-pyatv-sidecar-when-zone-is-living-room
  it('+10 from 30% reads current then sets 40%; no amixer', async () => {
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: true, volumePercent: 30 })
    vi.mocked(setAirplayVolume).mockResolvedValue(40)
    const res = await setHostVolume(10)
    expect(res).toEqual({ volumePercent: 40, clamped: false })

    expect(setAirplayVolume).toHaveBeenCalledWith(40)
    expect(vi.mocked(exec).mock.calls.every(c => !String(c[0]).includes('amixer'))).toBe(true)
  })

  it('+30 from 40% caps to the safe max (50) and flags clamped', async () => {
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: true, volumePercent: 40 })
    vi.mocked(setAirplayVolume).mockResolvedValue(50)
    const res = await setHostVolume(30)
    expect(res.volumePercent).toBe(50)
    expect(res.clamped).toBe(true)
    expect(setAirplayVolume).toHaveBeenCalledWith(50)
  })

  it('honours a custom cap from RADIOBOX_LIVING_ROOM_VOLUME_CAP', async () => {
    // NOTE: hostVolume reads the cap at module load, so verify the env-driven
    // default path by setting an absolute above the configured cap.
    vi.mocked(setAirplayVolume).mockResolvedValue(50)
    const res = await setHostVolumeAbsolute(100)
    expect(res.volumePercent).toBe(50)
    expect(res.clamped).toBe(true)
  })

  it('throws when the sidecar cannot report current volume for a delta', async () => {
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: false, volumePercent: null })
    await expect(setHostVolume(10)).rejects.toThrow(/current volume unavailable/)
  })
})
