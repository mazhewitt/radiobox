import { describe, it, expect } from 'vitest'
import { login, type LoginPage } from '../../src/auth.js'

const SIGNIN = 'https://account.bbc.com/auth?ptrt=x'
const SOUNDS = 'https://www.bbc.co.uk/sounds'

interface FakeOpts {
  /** URL the page lands on after navigating to the sign-in entry point. */
  landing: string
  /** Fields that never become visible (waitFor rejects like Playwright's timeout). */
  hiddenFields?: Array<'email' | 'password'>
  /** URL after the final sign-in click; a login URL simulates wrong credentials. */
  afterSubmit?: string
}

function fakePage(opts: FakeOpts) {
  const calls: string[] = []
  let current = 'about:blank'
  const timeoutError = (what: string, ms: number) =>
    Object.assign(new Error(`Timeout ${ms}ms exceeded waiting for ${what}`), { name: 'TimeoutError' })

  const fieldFor = (selector: string): 'email' | 'password' =>
    selector.includes('password') ? 'password' : 'email'

  const page = {
    url: () => current,
    locator: (selector: string) => ({
      first: () => {
        const field = fieldFor(selector)
        return {
          waitFor: async (o: { state: string; timeout: number }) => {
            calls.push(`waitFor:${field}:${o.state}:${o.timeout}`)
            if (opts.hiddenFields?.includes(field)) throw timeoutError(field, o.timeout)
          },
          fill: async (value: string) => { calls.push(`fill:${field}:${value}`) },
        }
      },
    }),
    getByRole: (role: string, o: { name: RegExp }) => ({
      first: () => ({
        click: async () => {
          calls.push(`click:${role}:${o.name.source}`)
          if (o.name.source.startsWith('^sign in$')) current = opts.afterSubmit ?? SOUNDS
        },
      }),
    }),
    waitForLoadState: async (state: string) => { calls.push(`loadState:${state}`) },
    waitForURL: async (pred: (u: URL) => boolean, o: { timeout: number }) => {
      calls.push(`waitForURL:${o.timeout}`)
      if (!pred(new URL(current))) throw timeoutError('URL', o.timeout)
    },
  }
  const navigate = async (url: string) => {
    calls.push(`goto:${url}`)
    current = opts.landing
  }
  return { page: page as unknown as LoginPage, navigate, calls }
}

describe('login', () => {
  it('short-circuits when BBC redirects away from sign-in (already signed in)', async () => {
    const f = fakePage({ landing: SOUNDS })
    await login(f.page, 'a@b.c', 'pw', f.navigate)
    expect(f.calls).toEqual(['goto:https://account.bbc.com/signin'])
  })

  it('fills email, continues, fills password, signs in and waits to leave sign-in', async () => {
    const f = fakePage({ landing: SIGNIN })
    await login(f.page, 'a@b.c', 'pw', f.navigate)
    expect(f.calls).toEqual([
      'goto:https://account.bbc.com/signin',
      'waitFor:email:visible:10000',
      'fill:email:a@b.c',
      'click:button:continue|next|sign in',
      'loadState:domcontentloaded',
      'waitFor:password:visible:10000',
      'fill:password:pw',
      'click:button:^sign in$|continue',
      'waitForURL:20000',
    ])
  })

  it('rejects when wrong credentials leave the page on sign-in', async () => {
    const f = fakePage({ landing: SIGNIN, afterSubmit: SIGNIN + '&error=1' })
    await expect(login(f.page, 'a@b.c', 'bad', f.navigate)).rejects.toThrow(/Timeout 20000ms/)
  })

  it('rejects with the field timeout when the email field never appears', async () => {
    const f = fakePage({ landing: SIGNIN, hiddenFields: ['email'] })
    await expect(login(f.page, 'a@b.c', 'pw', f.navigate)).rejects.toThrow(/Timeout 10000ms.*email/)
    expect(f.calls).not.toContain('fill:email:a@b.c')
  })

  it('rejects with the field timeout when the password field never appears', async () => {
    const f = fakePage({ landing: SIGNIN, hiddenFields: ['password'] })
    await expect(login(f.page, 'a@b.c', 'pw', f.navigate)).rejects.toThrow(/Timeout 10000ms.*password/)
    expect(f.calls).not.toContain('fill:password:pw')
  })
})
