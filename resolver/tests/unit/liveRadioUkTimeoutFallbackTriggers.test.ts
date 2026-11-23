/**
 * live-radio: a UK play chosen on the transient-timeout rule falls back to WW
 * when it fails. playRoute.test.ts covers the fallback itself; this file
 * proves each failure trigger the scenario names reaches that fallback on its
 * own: a 403 (mpv exits, /state error), an mpv exit to idle, and a stream
 * whose `playback-time` never advances inside the shortened 6 s window.
 */
import Fastify from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import type { Resolver, ContentQuery } from '../../src/resolver/index.js'
import type { Resolved } from '../../src/types.js'

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'loading',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: 'spawned',
  })),
  pausePlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  getState: vi.fn(),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'Radio 4' ? 'bbc_radio_fourfm' : null),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
}))

vi.mock('../../src/schedules.js', () => ({
  fetchSchedule: vi.fn(),
}))

import { startPlayback, getState as mockGetState } from '../../src/playback.js'
import { OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS } from '../../src/liveFallbackBudget.js'

function liveResolved(feed: 'uk' | 'ww', basis: string): Resolved {
  return {
    tier: 'tier2',
    title: 'Radio 4',
    stream_url: `https://example.invalid/${feed}/r4.m3u8`,
    programme_id: null,
    vpid: null,
    expires_at: null,
    live_feed_basis: basis as any,
  }
}

function makeResolver(): Resolver {
  return {
    resolveContent: vi.fn(async (q: ContentQuery) =>
      q.kind === 'live_radio' && q.forceFeed === 'ww' ? liveResolved('ww', 'uk_play_failed') : liveResolved('uk', 'timeout_recent_gb')),
    searchAudio: vi.fn(),
  }
}

async function playRadio4(resolver: Resolver) {
  const app = Fastify()
  registerPlayRoute(app, { resolver })
  return app.inject({ method: 'POST', url: '/play', payload: { kind: 'live_radio', name: 'Radio 4' } })
}

function expectOneWwReplay(resolver: Resolver) {
  expect(resolver.resolveContent).toHaveBeenCalledTimes(2)
  expect(resolver.resolveContent).toHaveBeenNthCalledWith(2, { kind: 'live_radio', name: 'Radio 4', forceFeed: 'ww' })
  expect(startPlayback).toHaveBeenCalledTimes(2)
  expect(vi.mocked(startPlayback).mock.calls[1][0]).toMatchObject({ url: 'https://example.invalid/ww/r4.m3u8' })
}

beforeEach(() => {
  vi.clearAllMocks()
})

afterEach(() => {
  vi.useRealTimers()
})

describe('live-radio override-UK play: each first-playing failure falls back to WW', () => {
  const terminalTriggers = [
    { name: 'a 403 (mpv exits, /state error)', state: { state: 'error', title: 'Radio 4', error: { reason: 'playback_exited', message: 'HTTP 403' } } },
    { name: 'an mpv exit to idle', state: { state: 'idle', title: 'Radio 4' } },
  ]
  for (const trigger of terminalTriggers) {
    // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
    it(`replays on WW once after ${trigger.name}`, async () => {
      vi.mocked(mockGetState).mockImplementation(() => trigger.state as any)
      const resolver = makeResolver()

      const response = await playRadio4(resolver)

      expect(response.statusCode).toBe(200)
      expect(response.json()).toMatchObject({ state: 'loading', started_at: 'spawned' })
      expectOneWwReplay(resolver)
    })
  }

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it('replays on WW once when playback-time does not advance within the 6 s window', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] })
    // UK reports playing but playback-time is frozen.
    vi.mocked(mockGetState).mockImplementation(() =>
      ({ state: 'playing', title: 'Radio 4', source: 'tier2', mediaTime: 5, startedAt: 'uk' }) as any)
    const resolver = makeResolver()

    let settled = false
    const pending = playRadio4(resolver).then(r => { settled = true; return r })
    const deadline = Date.now() + OVERRIDE_UK_FIRST_PLAYING_TIMEOUT_MS
    while (Date.now() < deadline - 200) {
      await vi.advanceTimersByTimeAsync(100)
    }
    // Still inside the 6 s window: no fallback yet.
    expect(settled).toBe(false)
    expect(startPlayback).toHaveBeenCalledTimes(1)

    for (let i = 0; i < 100 && !settled; i++) {
      await vi.advanceTimersByTimeAsync(100)
    }
    const response = await pending

    expect(Date.now()).toBeLessThanOrEqual(deadline + 500)
    expect(response.statusCode).toBe(200)
    expect(response.json()).toMatchObject({ state: 'loading', started_at: 'spawned' })
    expectOneWwReplay(resolver)
  })
})
