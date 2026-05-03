import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../src/browser.js', () => ({
  getContext: vi.fn(),
}))

import { getContext } from '../../src/browser.js'
import { getCookieHeader, isBbcRelatedUrl } from '../../src/cookieJar.js'

describe('cookieJar', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('asks Playwright for BBC auth cookies across all known subdomains plus the target BBC media host', async () => {
    const cookies = vi.fn(async () => [
      { name: 'BBC-SESSION', value: 'abc123' },
      { name: 'BBC-UID', value: 'user456' },
    ])
    vi.mocked(getContext).mockResolvedValue({ cookies } as any)

    const header = await getCookieHeader('https://a.files.bbci.co.uk/ms6/live/example.mpd')

    // Auth cookies live across www.bbc.co.uk, account.bbc.com,
    // session.bbc.co.uk and open.live.bbc.co.uk; we ask for all of them
    // plus the explicit target so MediaSelector / segment fetches see
    // the full session.
    expect(cookies).toHaveBeenCalledWith([
      'https://www.bbc.co.uk',
      'https://account.bbc.com',
      'https://session.bbc.co.uk',
      'https://open.live.bbc.co.uk',
      'https://a.files.bbci.co.uk/ms6/live/example.mpd',
    ])
    expect(header).toBe('BBC-SESSION=abc123; BBC-UID=user456')
  })

  it('does not ask Playwright for unrelated target hosts', async () => {
    const cookies = vi.fn(async () => [{ name: 'BBC-SESSION', value: 'abc123' }])
    vi.mocked(getContext).mockResolvedValue({ cookies } as any)

    await getCookieHeader('https://example.invalid/audio.mp3')

    expect(cookies).toHaveBeenCalledWith([
      'https://www.bbc.co.uk',
      'https://account.bbc.com',
      'https://session.bbc.co.uk',
      'https://open.live.bbc.co.uk',
    ])
  })

  it('recognises BBC and BBCi hosts only', () => {
    expect(isBbcRelatedUrl('https://www.bbc.co.uk/sounds')).toBe(true)
    expect(isBbcRelatedUrl('https://a.files.bbci.co.uk/audio.mpd')).toBe(true)
    expect(isBbcRelatedUrl('https://example.invalid/audio.mp3')).toBe(false)
  })
})
