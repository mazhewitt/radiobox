import { describe, it, expect, vi, beforeEach } from 'vitest'

const state: { state: string; mediaTime?: number | null; title?: string; startedAt?: string } = {
  state: 'playing',
  mediaTime: 1.0,
  title: 'Radio 4',
}

vi.mock('../../src/playback.js', () => ({
  getState: () => ({ ...state }),
}))

import { waitForPlayingOrError } from '../../src/firstPlaying.js'
import { runWithTurnId } from '../../src/span.js'

async function runCaptured(timeoutMs: number) {
  const lines: any[] = []
  const log = { info: (obj: object) => lines.push(obj) }
  const result = await new Promise<Awaited<ReturnType<typeof waitForPlayingOrError>>>((resolve, reject) => {
    runWithTurnId('t-1', 'inherited', log, () => {
      waitForPlayingOrError(timeoutMs).then(resolve, reject)
    })
  })
  const span = lines.find(l => l.stage === 'resolver.mpv.first_playing')
  return { result, span }
}

describe('resolver.mpv.first_playing span ok', () => {
  beforeEach(() => {
    state.state = 'playing'
    state.mediaTime = 1.0
  })

  // spec: latency-observability/first-playing-span-captures-playback-start-latency
  it('emits ok:false with reason no_playback_time_advance when the poll times out', async () => {
    const { result, span } = await runCaptured(80)
    expect(result.state).toBe('error')
    expect(span).toBeDefined()
    expect(span.ok).toBe(false)
    expect(span.attrs.reason).toBe('no_playback_time_advance')
    expect(typeof span.dur_ms).toBe('number')
  })

  it('emits ok:true when playback-time advances', async () => {
    let t = 1.0
    Object.defineProperty(state, 'mediaTime', { get: () => (t += 0.6), set: () => {}, configurable: true })
    const { result, span } = await runCaptured(2000)
    Object.defineProperty(state, 'mediaTime', { value: 1.0, writable: true, configurable: true })
    expect(result.state).toBe('playing')
    expect(span.ok).toBe(true)
    expect(span.attrs.reason).toBeUndefined()
  })
})
