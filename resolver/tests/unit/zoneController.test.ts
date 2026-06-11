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

// NOTE: there is no moveContentToZone any more — the pw-metadata retarget verb
// does not relocate a running mpv on the deployed WirePlumber stack (verified on
// UTM 2026-06-09). Content is placed on the right sink at mpv launch instead
// (playback.buildMpvArgs `--audio-device=pipewire/<sink>` + reroutePlaybackBody).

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
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: true, volumePercent: 30, sidecarUp: true })
    expect(await createPipeWireController().isZoneReachable('living_room')).toBe(true)

    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: false, volumePercent: null, sidecarUp: true })
    expect(await createPipeWireController().isZoneReachable('living_room')).toBe(false)
  })

  it('moveContentStreamsToZone moves only librespot sink-inputs via the pulse-native pactl move (task 4.13)', async () => {
    // mpv is a native PipeWire client pinned at spawn (respawned on switch);
    // librespot is a pulse client that a restart would disconnect from Spotify
    // Connect — pactl move-sink-input relocates it live (proven on the Pi
    // 2026-06-11 where the pw-metadata retargets do nothing).
    const calls: string[] = []
    vi.mocked(exec).mockImplementation((cmd: any, _opts: any, cb?: any) => {
      const done = (cb ?? _opts) as (e: unknown, o: string, s: string) => void
      const c = String(cmd)
      calls.push(c)
      if (c.includes('list sink-inputs')) {
        done(null, JSON.stringify([
          { index: 607, properties: { 'application.name': 'librespot' } },
          { index: 99, properties: { 'application.name': 'speech-dispatcher' } },
        ]), '')
      } else done(null, '', '')
      return {} as any
    })
    await createPipeWireController().moveContentStreamsToZone!('living_room')
    expect(calls.some(c => c.includes('pactl') && c.includes('move-sink-input 607 living_room'))).toBe(true)
    expect(calls.some(c => c.includes('move-sink-input 99'))).toBe(false)
  })

  it('living_room probe THROWS when the sidecar itself is not answering (task 4.12)', async () => {
    // A sidecar that is down/booting cannot answer for the Onkyo — that is
    // "unknown", not "unreachable". The probe must throw so the play path can
    // retry through the boot window instead of demoting content to the kitchen.
    mockExec(DUMP)
    vi.mocked(getAirplayStatus).mockResolvedValue({ reachable: false, volumePercent: null, sidecarUp: false })
    await expect(createPipeWireController().isZoneReachable('living_room')).rejects.toThrow(/sidecar/)
  })
})
