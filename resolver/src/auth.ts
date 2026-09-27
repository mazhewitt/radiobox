import { Page } from 'playwright'
import fs from 'node:fs'
import { getPage, getContext } from './browser.js'
import { gotoDomContentLoaded } from './navigation.js'

const STORAGE_STATE_PATH = process.env.STORAGE_STATE_PATH ?? '/app/bbc-storage-state.json'
const BBC_ID_URL = 'https://account.bbc.com/signin'
const BBC_SOUNDS_HOST = 'www.bbc.co.uk'

export type AuthState = 'authenticated' | 'unauthenticated' | 'unknown'

let authState: AuthState = 'unknown'

export function getAuthState(): AuthState {
  return authState
}

export function getSessionInfo(): { authenticated: boolean; email: string | null } {
  const authenticated = authState === 'authenticated'
  const email = authenticated ? (process.env.BBC_ID_EMAIL ?? null) : null
  return { authenticated, email }
}

/**
 * Detect whether the current page is a BBC ID login page.
 *
 * BBC has rolled the sign-in flow through several URLs over time. The
 * canonical entry-point is `/signin`, but it now 302-redirects to a
 * single-page React app at `account.bbc.com/auth?...`. We accept any of
 * the known sign-in surfaces.
 */
export function isLoginPage(url: string): boolean {
  return /\/signin(\b|\/)/.test(url)
    || /account\.bbc\.com\/auth\b/.test(url)
    || /ssl\.bbc\.com\/id\/signin/.test(url)
}

/**
 * Perform the BBC ID login flow.
 *
 * BBC's sign-in page is a single-page React app whose form fields don't
 * always have stable accessible names — the email input renders without a
 * matching <label>, so `getByRole('textbox', { name: /email|username/i })`
 * misses it. We fall back through known IDs (`user-identifier-input`,
 * `username`, …) and a generic input[type=email|text] selector so the
 * locator survives BBC's incremental page rewrites.
 *
 * If BBC has already authenticated this Chromium (existing cookies), the
 * sign-in page redirects away before we can find the email field. We treat
 * that as "already logged in" and return early.
 *
 * `page` is a narrow port over the Playwright Page (only what the flow
 * touches) and `navigate` defaults to `gotoDomContentLoaded` on the real
 * page, so unit tests can drive the flow with a fake page.
 */
export type LoginPage = Pick<Page, 'url' | 'locator' | 'getByRole' | 'waitForLoadState' | 'waitForURL'>

export async function login(
  page: LoginPage,
  email: string,
  password: string,
  navigate: (url: string) => Promise<unknown> = (url) => gotoDomContentLoaded(page as Page, url),
): Promise<void> {
  await navigate(BBC_ID_URL)

  if (!isLoginPage(page.url())) {
    // Already authenticated — BBC redirected us away from /signin.
    return
  }

  const emailField = page.locator(
    [
      '#user-identifier-input',
      '#username',
      'input[name="username"]',
      'input[name="email"]',
      'input[type="email"]',
      'input[autocomplete="username"]',
    ].join(', '),
  ).first()
  await emailField.waitFor({ state: 'visible', timeout: 10_000 })
  await emailField.fill(email)
  await page.getByRole('button', { name: /continue|next|sign in/i }).first().click()
  await page.waitForLoadState('domcontentloaded')

  const passwordField = page.locator(
    [
      '#password-input',
      '#password',
      'input[name="password"]',
      'input[type="password"]',
      'input[autocomplete="current-password"]',
    ].join(', '),
  ).first()
  await passwordField.waitFor({ state: 'visible', timeout: 10_000 })
  await passwordField.fill(password)
  await page.getByRole('button', { name: /^sign in$|continue/i }).first().click()
  await page.waitForURL((url) => !isLoginPage(url.toString()), { timeout: 20_000 })
}

/** Save browser storage state to disk. */
export async function saveStorageState(): Promise<void> {
  const context = await getContext()
  await context.storageState({ path: STORAGE_STATE_PATH })
  authState = 'authenticated'
}

/**
 * Trigger a full login sequence using env vars, then save storage state.
 * Throws if credentials are not configured or login fails.
 */
export async function loginWithEnvCredentials(): Promise<void> {
  const email = process.env.BBC_ID_EMAIL
  const password = process.env.BBC_ID_PASSWORD

  if (!email || !password) {
    throw new Error('BBC_ID_EMAIL and BBC_ID_PASSWORD must be set to log in')
  }

  const page = await getPage()
  await login(page, email, password)
  await saveStorageState()
}

/**
 * Check if a post-navigation URL indicates a login redirect,
 * and if so, re-authenticate automatically then retry the original URL.
 */
export async function handleLoginRedirect(page: Page, originalUrl: string): Promise<boolean> {
  if (!isLoginPage(page.url())) return false

  const email = process.env.BBC_ID_EMAIL
  const password = process.env.BBC_ID_PASSWORD
  if (!email || !password) {
    authState = 'unauthenticated'
    return false
  }

  await login(page, email, password)
  await saveStorageState()
  await gotoDomContentLoaded(page, originalUrl)
  return true
}

/** Set auth state based on whether storage state file exists at startup. */
export function initAuthState(): void {
  authState = fs.existsSync(STORAGE_STATE_PATH) ? 'authenticated' : 'unauthenticated'
}
