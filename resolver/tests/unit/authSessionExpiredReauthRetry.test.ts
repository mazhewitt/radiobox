import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// handleLoginRedirect drives the real login flow and the real save; only the
// browser edges are doubled: the navigation helper (moves the fake page) and
// the browser context (records the storage-state write).
const h = vi.hoisted(() => {
  process.env.STORAGE_STATE_PATH = '/tmp/radiobox-test-storage-state.json'
  return {
    calls: [] as string[],
    current: { url: 'about:blank' },
  }
})

vi.mock('../../src/navigation.js', () => ({
  gotoDomContentLoaded: async (_page: unknown, url: string) => {
    h.calls.push(`goto:${url}`)
    // The sign-in entry point lands on the login SPA; anything else lands where asked.
    h.current.url = url === 'https://account.bbc.com/signin' ? 'https://account.bbc.com/auth?ptrt=x' : url
    return null
  },
}))

vi.mock('../../src/browser.js', () => ({
  getPage: async () => { throw new Error('not used') },
  getContext: async () => ({
    storageState: async (o: { path: string }) => { h.calls.push(`saveState:${o.path}`) },
  }),
}))

import { handleLoginRedirect, getAuthState } from '../../src/auth.js'

const ORIGINAL = 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm'

function fakePage() {
  const page = {
    url: () => h.current.url,
    locator: (selector: string) => ({
      first: () => ({
        waitFor: async () => {},
        fill: async (value: string) => {
          h.calls.push(`fill:${selector.includes('password') ? 'password' : 'email'}:${value}`)
        },
      }),
    }),
    getByRole: (_role: string, o: { name: RegExp }) => ({
      first: () => ({
        click: async () => {
          if (o.name.source.startsWith('^sign in$')) {
            h.calls.push('submit')
            h.current.url = 'https://www.bbc.co.uk/sounds'
          }
        },
      }),
    }),
    waitForLoadState: async () => {},
    waitForURL: async () => {},
  }
  return page as never
}

describe('handleLoginRedirect (session expired)', () => {
  const saved = { email: process.env.BBC_ID_EMAIL, password: process.env.BBC_ID_PASSWORD }

  beforeEach(() => {
    h.calls.length = 0
    process.env.BBC_ID_EMAIL = 'me@example.com'
    process.env.BBC_ID_PASSWORD = 'secret'
  })

  afterEach(() => {
    process.env.BBC_ID_EMAIL = saved.email
    process.env.BBC_ID_PASSWORD = saved.password
    if (saved.email === undefined) delete process.env.BBC_ID_EMAIL
    if (saved.password === undefined) delete process.env.BBC_ID_PASSWORD
  })

  // spec: browser-control/session-expired-automatic-re-authentication
  it('detects the login redirect, re-authenticates with stored credentials, saves state, then retries the original URL', async () => {
    // A BBC Sounds navigation was redirected to the BBC ID login page.
    h.current.url = 'https://account.bbc.com/auth?ptrt=' + encodeURIComponent(ORIGINAL)

    const handled = await handleLoginRedirect(fakePage(), ORIGINAL)

    expect(handled).toBe(true)
    expect(h.calls).toEqual([
      'goto:https://account.bbc.com/signin',
      'fill:email:me@example.com',
      'fill:password:secret',
      'submit',
      'saveState:/tmp/radiobox-test-storage-state.json',
      `goto:${ORIGINAL}`,
    ])
    expect(getAuthState()).toBe('authenticated')
    expect(h.current.url).toBe(ORIGINAL)
  })

  it('does nothing when the navigation did not land on a login page', async () => {
    h.current.url = ORIGINAL

    const handled = await handleLoginRedirect(fakePage(), ORIGINAL)

    expect(handled).toBe(false)
    expect(h.calls).toEqual([])
  })
})
