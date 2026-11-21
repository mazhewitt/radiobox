/**
 * Episode-memory write triggers (bbc-episode-navigation task 1.4).
 *
 * The store updates in RAM on every `playback-time` tick (~1/s) and only
 * touches the file on the four durable moments: end-of-file, pause, stop, and
 * the next play (design.md Risks — "naive write-through would hammer the
 * disk"). These tests drive the real observers with the existing mpv event
 * doubles and a fake memory that counts `observe` / `markEof` / `save`.
 */
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'
import { parseMpvMessages } from '../../src/mpvEvents.js'
import {
  attachEpisodeMemory,
  detachEpisodeMemory,
  type EpisodeMemorySink,
} from '../../src/episodeMemoryHooks.js'
import {
  setCurrentStateInternal,
  __setContentRefForTests,
  startPlayback,
  stopPlayback,
  initAudioOut,
  type PlaybackState,
} from '../../src/playback.js'

function makeFakeMemory() {
  return {
    observe: vi.fn(),
    markEof: vi.fn(),
    save: vi.fn(),
  } satisfies EpisodeMemorySink
}

const ON_DEMAND: PlaybackState = {
  state: 'playing',
  title: 'More or Less — Is every card shuffle unique?',
  source: 'tier1',
  programmeId: 'b006qshd',
  episodePid: 'm001abcd',
  mediaTime: 840,
  duration: 1680,
}

const LIVE: PlaybackState = {
  state: 'playing',
  title: 'BBC Radio 4',
  source: 'tier2',
  stationId: 'bbc_radio_fourfm',
  mediaTime: 840,
  duration: null,
}

let memory: ReturnType<typeof makeFakeMemory>

beforeEach(() => {
  memory = makeFakeMemory()
  attachEpisodeMemory(memory)
  initAudioOut('null')
  setCurrentStateInternal({ ...ON_DEMAND })
  __setContentRefForTests({
    url: 'https://example.invalid/mol.mp3',
    title: 'More or Less',
    source: 'tier1',
    tier: 'tier1',
    cookieRequired: false,
  })
})

afterEach(() => {
  detachEpisodeMemory()
  setCurrentStateInternal({ state: 'idle' })
  __setContentRefForTests(null)
})

function emit(name: string, data: unknown): void {
  parseMpvMessages(JSON.stringify({ event: 'property-change', name, data }) + '\n')
}

describe('episode memory write triggers', () => {
  it('updates RAM on a playback-time tick and does not write the file', () => {
    emit('playback-time', 900)

    expect(memory.observe).toHaveBeenCalledWith('m001abcd', 'b006qshd', 900, 1680)
    expect(memory.save).not.toHaveBeenCalled()
  })

  // spec: episode-navigation/finishing-an-episode-marks-it-heard
  it('marks eof and writes the file on eof-reached', () => {
    emit('eof-reached', true)

    expect(memory.markEof).toHaveBeenCalledWith('m001abcd')
    expect(memory.save).toHaveBeenCalledTimes(1)
  })

  it('writes the file on pause', () => {
    emit('pause', true)

    expect(memory.observe).toHaveBeenCalledWith('m001abcd', 'b006qshd', 840, 1680)
    expect(memory.save).toHaveBeenCalledTimes(1)
  })

  // spec: episode-navigation/stopping-late-marks-it-heard-without-end-of-file
  // spec: episode-navigation/stopping-part-way-records-a-resume-position
  it('writes the file on stop', async () => {
    await stopPlayback()

    expect(memory.observe).toHaveBeenCalledWith('m001abcd', 'b006qshd', 840, 1680)
    expect(memory.save).toHaveBeenCalledTimes(1)
  })

  it('writes the outgoing item before the next play starts', async () => {
    await startPlayback(
      {
        url: 'https://example.invalid/next.mp3',
        title: 'The Infinite Monkey Cage',
        source: 'tier1',
        tier: 'tier1',
        cookieRequired: false,
        programmeId: 'b00snr0w',
        episodePid: 'm00xyz12',
      },
      'null',
    )

    // The outgoing episode, not the incoming one.
    expect(memory.observe).toHaveBeenCalledWith('m001abcd', 'b006qshd', 840, 1680)
    expect(memory.save).toHaveBeenCalledTimes(1)
  })

  it('ignores live radio entirely', async () => {
    setCurrentStateInternal({ ...LIVE })

    emit('playback-time', 900)
    emit('pause', true)
    setCurrentStateInternal({ ...LIVE })
    emit('eof-reached', true)
    setCurrentStateInternal({ ...LIVE })
    await stopPlayback()

    expect(memory.observe).not.toHaveBeenCalled()
    expect(memory.markEof).not.toHaveBeenCalled()
    expect(memory.save).not.toHaveBeenCalled()
  })
})
