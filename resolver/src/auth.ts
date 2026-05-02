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

/** Detect whether the current page is a BBC ID login page. */
export function isLoginPage(url: string): boolean {
  return url.includes('account.bbc.com/signin') || url.includes('ssl.bbc.com/id/signin')
}

/** Perform the BBC ID login flow using a11y locators. */
export async function login(page: Page, email: string, password: string): Promise<void> {
  await gotoDomContentLoaded(page, BBC_ID_URL)

  // Enter email/username
  await page.getByRole('textbox', { name: /email|username/i }).fill(email)
  await page.getByRole('button', { name: /continue|next/i }).click()
  await page.waitForLoadState('domcontentloaded')

  // Enter password
  await page.getByRole('textbox', { name: /password/i }).fill(password)
  await page.getByRole('button', { name: /^sign in$/i }).click()
  await page.waitForURL((url) => !isLoginPage(url.toString()), { timeout: 15_000 })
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
