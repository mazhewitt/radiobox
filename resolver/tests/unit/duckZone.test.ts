/**
 * Zone-aware ducking (pipewire-airplay-zones, tasks 5.1–5.3).
 *
 * Duck attenuates only when content is on the kitchen sink (shares the speaker
 * with voice feedback); it is a no-op on living_room. Restore is zone-agnostic:
 * it undoes exactly what a prior duck applied (the wasDucked flag), so a
 * zone switch between duck and restore stays balanced.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  duckPlayback,
  restorePlayback,
  __setPlaybackStateForTests,
} from '../../src/playback.js'
import { __resetVolumeStateForTests } from '../../src/volume.js'
import { __setMpvProcessForTests } from '../../src/mpvProcess.js'
import {
  __setSendIpcCommandForTests,
} from '../../src/mpvIpc.js'
import {
  initZoneState,
  setZone,
  __resetZoneStateForTests,
  type PipeWireController,
} from '../../src/zone.js'

function controller(): PipeWireController {
  return {
    listAvailableZones: vi.fn(async () => ['kitchen', 'living_room']),
    isZoneReachable: vi.fn(async () => true),
  }
}

let sent: unknown[]
let dir: string

beforeEach(async () => {
  sent = []
  dir = mkdtempSync(join(tmpdir(), 'zone-duck-'))
  __resetZoneStateForTests()
  __resetVolumeStateForTests()
  await initZoneState({ controller: controller(), statePath: join(dir, 'zone.json'), airplaySession: async () => {} })
  __setMpvProcessForTests({ exitCode: null })
  __setPlaybackStateForTests('playing')
  __setSendIpcCommandForTests(async (cmd: any) => { sent.push(cmd) })
})

afterEach(() => {
  __setMpvProcessForTests(null)
  __setSendIpcCommandForTests(null)
  rmSync(dir, { recursive: true, force: true })
})

describe('duck is gated on the active zone', () => {
  // spec: speaker-zones/duck-attenuates-when-content-is-in-the-kitchen
  it('attenuates when content is in the kitchen (ducked:true)', async () => {
    const res = await duckPlayback(20)
    expect(res.ducked).toBe(true)
    expect(res.current_volume_percent).toBe(10) // 100 * 10^(-20/20)
    expect(sent).toContainEqual({ command: ['set_property', 'volume', 10] })
  })

  // spec: speaker-zones/duck-is-a-no-op-when-content-is-in-the-living-room
  it('is a no-op when content is in the living room (ducked:false), sends no IPC', async () => {
    await setZone('living_room')
    const res = await duckPlayback(20)
    expect(res.ducked).toBe(false)
    expect(res.reason).toBe('zone_living_room')
    expect(sent).toHaveLength(0)
    // A paired restore is also a no-op (nothing was attenuated).
    const restored = await restorePlayback()
    expect(restored.restored).toBe(false)
  })
})

describe('restore stays balanced across a zone switch', () => {
  // spec: speaker-zones/zone-switch-between-duck-and-restore-stays-balanced
  it('restores the pre-duck volume even if the zone moved to living_room after the duck', async () => {
    const ducked = await duckPlayback(20)
    expect(ducked.ducked).toBe(true)
    await setZone('living_room') // zone moves mid-chime
    const restored = await restorePlayback()
    expect(restored.restored).toBe(true)
    expect(restored.current_volume_percent).toBe(100)
    expect(sent).toContainEqual({ command: ['set_property', 'volume', 100] })
  })

  // spec: speaker-zones/zone-switch-between-duck-and-restore-stays-balanced
  it('a no-op duck (living_room) is not "restored" into an attenuation after switching to kitchen', async () => {
    await setZone('living_room')
    const ducked = await duckPlayback(20)
    expect(ducked.ducked).toBe(false)
    await setZone('kitchen') // back to kitchen before restore
    const restored = await restorePlayback()
    expect(restored.restored).toBe(false)
    expect(restored.reason).toBe('no_prior_duck')
    // No volume IPC was ever sent.
    expect(sent).toHaveLength(0)
  })
})
