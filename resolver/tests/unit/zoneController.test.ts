/**
 * The concrete PipeWire adapter (createPipeWireController) — the parts that are
 * pure parsing/selection logic over `pw-dump`, with exec mocked. The exact
 * retarget verb is gate-pending (1.6); what we lock down here is that a zone
 * move touches ONLY content streams (mpv/librespot) and never voice feedback,
 * which is the always-kitchen safety belt (critic blocking #2).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('node:child_process', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:child_process')>()
  return { ...actual, exec: vi.fn() }
})
vi.mock('../../src/airplaySidecar.js', () => ({
  getAirplayStatus: vi.fn(),
  setAirplaySession: vi.fn(async () => {}),
}))

import { exec } from 'node:child_process'
import { getAirplayStatus } from '../../src/airplaySidecar.js'
import { createPipeWireController } from '../../src/zone.js'

// A graph with: the kitchen+living_room sinks, an mpv content stream, a
// librespot content stream, and a piper notification stream.
const DUMP = JSON.stringify([
  { id: 10, info: { props: { 'media.class': 'Audio/Sink', 'node.name': 'kitchen', 'object.serial': 100 } } },
  { id: 11, info: { props: { 'media.class': 'Audio/Sink', 'node.name': 'living_room', 'object.serial': 101 }, state: 'running' } },
  { id: 20, info: { props: { 'media.class': 'Stream/Output/Audio', 'application.name': 'mpv', 'object.serial': 200 } } },
  { id: 21, info: { props: { 'media.class': 'Stream/Output/Audio', 'application.name': 'librespot', 'object.serial': 201 } } },
  { id: 22, info: { props: { 'media.class': 'Stream/Output/Audio', 'application.name': 'piper', 'media.role': 'Notification', 'object.serial': 202 } } },
])

beforeEach(() => vi.clearAllMocks())

function mockExec(dump: string) {
  vi.mocked(exec).mockImplementation((cmd: any, _opts: any, cb?: any) => {
    const done = (cb ?? _opts) as (e: unknown, o: string, s: string) => void
    const c = String(cmd)
    if (c.includes('pw-dump')) done(null, dump, '')
    else if (c.includes('pw-metadata')) done(null, '', '')
    else done(new Error(`unexpected: ${c}`), '', '')
    return {} as any
  })
}

describe('createPipeWireController.moveContentToZone', () => {
  it('retargets only mpv + librespot, never the notification stream', async () => {
    mockExec(DUMP)
    await createPipeWireController().moveContentToZone('living_room')

    const meta = vi.mocked(exec).mock.calls.map(c => String(c[0])).filter(c => c.includes('pw-metadata'))
    // mpv (200) and librespot (201) point at living_room's serial (101); piper (202) untouched.
    expect(meta.some(c => c.includes('pw-metadata 200 target.object 101'))).toBe(true)
    expect(meta.some(c => c.includes('pw-metadata 201 target.object 101'))).toBe(true)
    expect(meta.some(c => c.includes('202'))).toBe(false)
    expect(meta).toHaveLength(2)
  })

  it('throws when the target zone sink is absent', async () => {
    mockExec(JSON.stringify([])) // empty graph
    await expect(createPipeWireController().moveContentToZone('living_room')).rejects.toThrow(/sink not found/)
  })
})

describe('createPipeWireController.listAvailableZones / isZoneReachable', () => {
  it('lists sinks present in the graph (kitchen DAC + living_room pipe-sink)', async () => {
    mockExec(DUMP)
    expect(await createPipeWireController().listAvailableZones()).toEqual(['kitchen', 'living_room'])
  })

  it('kitchen is reachable when its sink is present in the graph', async () => {
    mockExec(DUMP)
    expect(await createPipeWireController().isZoneReachable('kitchen')).toBe(true)
  })

  it('kitchen is unreachable when its sink is absent', async () => {
    mockExec(JSON.stringify([])) // empty graph
    expect(await createPipeWireController().isZoneReachable('kitchen')).toBe(false)
  })

  it('living_room reachability comes from the pyatv sidecar, not the graph', async () => {
    // Graph state is irrelevant for living_room: the Onkyo is AirPlay-2-only,
    // so the sidecar is the source of truth.
    mockExec(DUMP)
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: true, volumePercent: 30 })
    expect(await createPipeWireController().isZoneReachable('living_room')).toBe(true)

    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: false, volumePercent: null })
    expect(await createPipeWireController().isZoneReachable('living_room')).toBe(false)
  })
})
