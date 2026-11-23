/**
 * speaker-zones: voice feedback (wake earcon, timer chime, TTS) stays on the
 * kitchen sink while content follows the active zone to the living room.
 *
 * This is the resolver half. The producers (satellite pw-play, radiobox-tts)
 * tag their streams `media.role=Notification` and the WirePlumber rule pins
 * that role to `kitchen`; those halves are proven in the satellite and tts
 * tests. What can still drag a voice-feedback stream off the kitchen is the
 * zone switch itself, which relocates live pulse streams with
 * `pactl move-sink-input`. These tests switch the zone to `living_room` with
 * the real PipeWire controller (exec mocked) and a graph holding content AND
 * voice-feedback streams, then check that content lands on `living_room`
 * (mpv respawned on that sink, librespot moved there) and that no
 * voice-feedback stream is moved.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:child_process')>()
  return { ...actual, exec: vi.fn() }
})
vi.mock('../../src/airplaySidecar.js', () => ({
  getAirplayStatus: vi.fn(async () => ({ reachable: true, volumePercent: 30, sidecarUp: true })),
  setAirplaySession: vi.fn(async () => {}),
}))

import { exec } from 'node:child_process'
import {
  __resetZoneStateForTests,
  activePlaybackSink,
  createPipeWireController,
  getEffectiveZone,
  handleSpotifyPlayerEvent,
  initZoneState,
  setZone,
} from '../../src/zone.js'
import { buildMpvArgs } from '../../src/mpvArgs.js'

const LIBRESPOT = 607
const EARCON = 41
const CHIME = 42
const TTS = 43

const DUMP = JSON.stringify([
  { id: 10, info: { props: { 'media.class': 'Audio/Sink', 'node.name': 'kitchen' } } },
  { id: 11, info: { props: { 'media.class': 'Audio/Sink', 'node.name': 'living_room' } } },
])

// pipewire-pulse's view of the live streams: Spotify content plus pw-play
// voice-feedback streams as the producers open them (Notification role).
function notification(index: number, file: string) {
  return {
    index,
    properties: { 'application.name': 'pw-play', 'media.role': 'Notification', 'media.name': file },
  }
}
const SINK_INPUTS = JSON.stringify([
  { index: LIBRESPOT, properties: { 'application.name': 'librespot' } },
  notification(EARCON, '/opt/radiobox/canned/tick.wav'),
  notification(CHIME, '/opt/radiobox/chimes/timer-fire.wav'),
  notification(TTS, '/tmp/radiobox-tts/speech.wav'),
])

const commands: string[] = []
const respawnedMpvArgs: string[][] = []
let dir: string

function moved(index: number): string[] {
  return commands.filter(c => new RegExp(`move-sink-input ${index}\\b`).test(c))
}

async function switchToLivingRoomWithContentUp(): Promise<void> {
  await initZoneState({
    controller: createPipeWireController(),
    statePath: join(dir, 'zone.json'),
    airplaySession: async () => {},
    // The playback layer's reroute: respawn mpv on the active zone's sink.
    rerouteContent: async () => {
      respawnedMpvArgs.push(buildMpvArgs(
        { url: 'https://example.invalid/radio4.m3u8', title: 'radio4', source: 'tier2' },
        'pipewire',
        undefined,
        null,
        { targetSink: activePlaybackSink() ?? undefined },
      ))
    },
    hasActiveContent: () => true,
  })
  expect(getEffectiveZone()).toBe('kitchen')
  expect(await setZone('living_room')).toEqual({ ok: true, zone: 'living_room' })
  expect(getEffectiveZone()).toBe('living_room')
}

beforeEach(() => {
  __resetZoneStateForTests()
  dir = mkdtempSync(join(tmpdir(), 'zone-voice-feedback-'))
  commands.length = 0
  respawnedMpvArgs.length = 0
  vi.mocked(exec).mockImplementation((cmd: any, _opts: any, cb?: any) => {
    const done = (cb ?? _opts) as (e: unknown, o: string, s: string) => void
    const c = String(cmd)
    commands.push(c)
    if (c.includes('pw-dump')) done(null, DUMP, '')
    else if (c.includes('list sink-inputs')) done(null, SINK_INPUTS, '')
    else done(null, '', '')
    return {} as any
  })
})
afterEach(() => {
  __resetZoneStateForTests()
  rmSync(dir, { recursive: true, force: true })
})

describe('speaker-zones: voice feedback is not moved by the zone', () => {
  // spec: speaker-zones/chime-and-earcon-stay-local-regardless-of-zone
  it('earcon and timer chime streams stay on the kitchen sink while the active zone is living_room', async () => {
    await switchToLivingRoomWithContentUp()
    // A later content event on the living-room zone re-runs the stream move
    // while the earcon and chime are playing.
    await handleSpotifyPlayerEvent('playing')

    expect(moved(LIBRESPOT).length).toBeGreaterThanOrEqual(2)
    expect(moved(LIBRESPOT).every(c => c.endsWith(' living_room'))).toBe(true)
    expect(moved(EARCON)).toEqual([])
    expect(moved(CHIME)).toEqual([])
  })

  // spec: speaker-zones/tts-stays-in-the-kitchen-while-content-is-in-the-living-room
  it('TTS stream stays on the kitchen sink while content plays on living_room', async () => {
    await switchToLivingRoomWithContentUp()

    // Content: mpv respawned onto the living_room sink, librespot moved there.
    expect(respawnedMpvArgs).toHaveLength(1)
    expect(respawnedMpvArgs[0]).toContain('--audio-device=pipewire/living_room')
    expect(moved(LIBRESPOT)).toEqual(['pactl move-sink-input 607 living_room'])
    // TTS: left where WirePlumber put it (the kitchen pin).
    expect(moved(TTS)).toEqual([])
  })
})
