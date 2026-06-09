/**
 * pyatv sidecar client (pipewire-airplay-zones, tasks 4.5/6.1).
 *
 * The client wraps the radiobox-airplay sidecar's tiny HTTP contract. Transport
 * failures on /status degrade to "unreachable" (so the zone logic keeps content
 * in the kitchen); /volume failures throw (the user asked to change volume).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { getAirplayStatus, setAirplayVolume, setAirplaySession } from '../../src/airplaySidecar.js'

const fetchMock = vi.fn()
beforeEach(() => {
  vi.stubGlobal('fetch', fetchMock)
  fetchMock.mockReset()
})
afterEach(() => vi.unstubAllGlobals())

function jsonResponse(body: unknown, ok = true, status = 200): Response {
  return { ok, status, json: async () => body } as unknown as Response
}

describe('getAirplayStatus', () => {
  it('returns reachable + volume from the sidecar', async () => {
    fetchMock.mockResolvedValue(jsonResponse({ reachable: true, volume_percent: 33 }))
    expect(await getAirplayStatus()).toEqual({ reachable: true, volumePercent: 33 })
  })

  it('treats a non-2xx as unreachable', async () => {
    fetchMock.mockResolvedValue(jsonResponse({}, false, 503))
    expect(await getAirplayStatus()).toEqual({ reachable: false, volumePercent: null })
  })

  it('treats a transport error (sidecar down / timeout) as unreachable', async () => {
    fetchMock.mockRejectedValue(new Error('ECONNREFUSED'))
    expect(await getAirplayStatus()).toEqual({ reachable: false, volumePercent: null })
  })

  it('null volume when the sidecar omits it', async () => {
    fetchMock.mockResolvedValue(jsonResponse({ reachable: true }))
    expect(await getAirplayStatus()).toEqual({ reachable: true, volumePercent: null })
  })
})

describe('setAirplayVolume', () => {
  it('POSTs the percent and returns the observed value', async () => {
    fetchMock.mockResolvedValue(jsonResponse({ volume_percent: 40 }))
    const observed = await setAirplayVolume(40)
    expect(observed).toBe(40)
    const [, init] = fetchMock.mock.calls[0]
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({ percent: 40 })
  })

  it('throws on a non-2xx', async () => {
    fetchMock.mockResolvedValue(jsonResponse({}, false, 500))
    await expect(setAirplayVolume(40)).rejects.toThrow(/returned 500/)
  })

  it('throws when the response omits volume_percent', async () => {
    fetchMock.mockResolvedValue(jsonResponse({}))
    await expect(setAirplayVolume(40)).rejects.toThrow(/missing volume_percent/)
  })
})

describe('setAirplaySession', () => {
  it('POSTs the action to /session', async () => {
    fetchMock.mockResolvedValue(jsonResponse({ streaming: true }))
    await setAirplaySession('start')
    const [url, init] = fetchMock.mock.calls[0]
    expect(String(url)).toMatch(/\/session$/)
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({ action: 'start' })
  })

  it('throws on a non-2xx (so a failed start aborts the zone switch)', async () => {
    fetchMock.mockResolvedValue(jsonResponse({}, false, 503))
    await expect(setAirplaySession('start')).rejects.toThrow(/\/session start returned 503/)
  })

  it('throws on a transport error', async () => {
    fetchMock.mockRejectedValue(new Error('ECONNREFUSED'))
    await expect(setAirplaySession('stop')).rejects.toThrow(/ECONNREFUSED/)
  })
})
