import { afterEach, describe, expect, it, vi } from 'vitest'
import { errorMessage, fetchWithTimeout } from '../../src/fetchUtil.js'
import { ensureVpnReady } from '../../src/vpnGate.js'

// A fetch double that settles only when its abort signal fires (a hung upstream),
// rejecting with the same reason real undici fetch does: the signal's reason.
function hangingFetch(calls: RequestInit[] = []) {
  return vi.fn((_url: string, init: RequestInit) => {
    calls.push(init)
    return new Promise<Response>((_resolve, reject) => {
      init.signal?.addEventListener('abort', () => reject(init.signal!.reason))
    })
  })
}

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('errorMessage', () => {
  it('uses Error.message, else String()', () => {
    expect(errorMessage(new Error('boom'))).toBe('boom')
    expect(errorMessage('plain')).toBe('plain')
    expect(errorMessage(42)).toBe('42')
    expect(errorMessage(undefined)).toBe('undefined')
  })
})

describe('fetchWithTimeout', () => {
  it('rejects with an AbortError once timeoutMs elapses (same shape as the old controller.abort())', async () => {
    vi.useFakeTimers()
    const f = hangingFetch()
    vi.stubGlobal('fetch', f)
    const p = fetchWithTimeout('http://x/', { timeoutMs: 500 })
    const settled = expect(p).rejects.toMatchObject({ name: 'AbortError' })
    await vi.advanceTimersByTimeAsync(499)
    expect(f).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    await settled
  })

  it('sets X-Radiobox-Turn only when turnId is given, alongside caller headers', async () => {
    const calls: RequestInit[] = []
    const f = vi.fn(async (_u: string, init: RequestInit) => { calls.push(init); return new Response('ok') })
    await fetchWithTimeout('http://x/', { timeoutMs: 1000, headers: { accept: 'a' }, turnId: 't-1', fetchImpl: f as unknown as typeof fetch })
    await fetchWithTimeout('http://x/', { timeoutMs: 1000, headers: { accept: 'a' }, fetchImpl: f as unknown as typeof fetch })
    expect(calls[0].headers).toEqual({ accept: 'a', 'X-Radiobox-Turn': 't-1' })
    expect(calls[1].headers).toEqual({ accept: 'a' })
  })

  it('passes method/redirect through and aborts on a caller signal', async () => {
    const calls: RequestInit[] = []
    const f = hangingFetch(calls)
    const caller = new AbortController()
    const p = fetchWithTimeout('http://x/', { timeoutMs: 60_000, method: 'HEAD', redirect: 'follow', signal: caller.signal, fetchImpl: f as unknown as typeof fetch })
    caller.abort()
    await expect(p).rejects.toMatchObject({ name: 'AbortError' })
    expect(calls[0].method).toBe('HEAD')
    expect(calls[0].redirect).toBe('follow')
  })

  it('keeps the timeout armed across the consume step', async () => {
    vi.useFakeTimers()
    const f = vi.fn(async (_u: string, init: RequestInit) => new Response(new ReadableStream({
      start(c) { init.signal?.addEventListener('abort', () => c.error(init.signal!.reason)) },
    })))
    const p = fetchWithTimeout('http://x/', { timeoutMs: 100, fetchImpl: f as unknown as typeof fetch }, (r) => r.text())
    const settled = expect(p).rejects.toMatchObject({ name: 'AbortError' })
    await vi.advanceTimersByTimeAsync(100)
    await settled
  })
})

describe('ensureVpnReady', () => {
  it('throws vpn_unavailable unless connected via GB', async () => {
    await expect(ensureVpnReady(async () => ({ connected: true, detected_country: 'GB' }) as never)).resolves.toBeUndefined()
    await expect(ensureVpnReady(async () => ({ connected: true, detected_country: 'NL' }) as never)).rejects.toMatchObject({ kind: 'vpn_unavailable', status: 503 })
    await expect(ensureVpnReady(async () => ({ connected: false, detected_country: 'GB' }) as never)).rejects.toMatchObject({ kind: 'vpn_unavailable' })
  })
})
