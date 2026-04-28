import { describe, it, expect } from 'vitest'
import { mapMediaFieldsToState, type MediaFields } from '../../src/playback.js'

function fields(overrides: Partial<MediaFields> = {}): MediaFields {
  return {
    readyState: 4,
    paused: false,
    currentTime: 10,
    duration: 120,
    error: null,
    currentSrc: 'https://example.test/stream.m3u8',
    ...overrides,
  }
}

describe('mapMediaFieldsToState', () => {
  it('returns idle when no media element is present', () => {
    expect(mapMediaFieldsToState(null)).toEqual({ state: 'idle' })
  })

  it('maps an actively-playing media element to playing', () => {
    const s = mapMediaFieldsToState(fields())
    expect(s.state).toBe('playing')
    expect(s.mediaTime).toBe(10)
    expect(s.duration).toBe(120)
    expect(s.source).toBe('https://example.test/stream.m3u8')
  })

  it('maps a paused on-demand element with non-zero currentTime to paused', () => {
    const s = mapMediaFieldsToState(fields({ paused: true, currentTime: 42, duration: 120 }))
    expect(s.state).toBe('paused')
  })

  it('maps a paused on-demand element at currentTime=0 to stopped', () => {
    const s = mapMediaFieldsToState(fields({ paused: true, currentTime: 0, duration: 120 }))
    expect(s.state).toBe('stopped')
  })

  it('folds paused live streams (non-finite duration) to stopped regardless of currentTime', () => {
    const s = mapMediaFieldsToState(fields({ paused: true, currentTime: 1_776_591_739, duration: Infinity }))
    expect(s.state).toBe('stopped')
  })

  it('maps a non-paused element below HAVE_CURRENT_DATA to loading', () => {
    const s = mapMediaFieldsToState(fields({ readyState: 1, paused: false }))
    expect(s.state).toBe('loading')
  })

  it('maps a paused element below HAVE_CURRENT_DATA to loading (post-click transient, not stopped)', () => {
    // BBC's player wires the media element before play() fires; in that window
    // paused=true + readyState=0 + live offset must NOT read as "stopped".
    const s = mapMediaFieldsToState(fields({ readyState: 0, paused: true, currentTime: 0, duration: Infinity }))
    expect(s.state).toBe('loading')
  })

  it('maps a media error to error with code and message', () => {
    const s = mapMediaFieldsToState(fields({ error: { code: 4, message: 'DECODE_ERR' } }))
    expect(s.state).toBe('error')
    expect(s.error).toEqual({ code: 4, message: 'DECODE_ERR' })
  })

  it('reports duration as null for live streams (infinity)', () => {
    const s = mapMediaFieldsToState(fields({ duration: Infinity }))
    expect(s.duration).toBeNull()
  })

  it('omits source when currentSrc is empty', () => {
    const s = mapMediaFieldsToState(fields({ currentSrc: '' }))
    expect(s.source).toBeUndefined()
  })
})
