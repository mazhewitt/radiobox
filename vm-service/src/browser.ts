import { chromium, Browser, BrowserContext, Page } from 'playwright'
import fs from 'node:fs'

const STORAGE_STATE_PATH = process.env.STORAGE_STATE_PATH ?? 'bbc-storage-state.json'
const CDP_PORT = parseInt(process.env.CDP_PORT ?? '9222', 10)

export type BrowserState = 'starting' | 'ready' | 'crashed' | 'relaunching'

interface BrowserHandle {
  browser: Browser
  context: BrowserContext
  page: Page
  state: BrowserState
  lastError?: string
}

let handle: BrowserHandle | null = null

export async function launchBrowser(): Promise<void> {
  const storageState = fs.existsSync(STORAGE_STATE_PATH) ? STORAGE_STATE_PATH : undefined

  // Use system Chromium (not Playwright's bundled build) behind Xvfb.
  // Playwright's Chromium reports "HeadlessChrome" in the UA regardless of
  // headless:false and ignores --user-agent args — a custom build limitation.
  // System Chromium has a normal fingerprint and supports PulseAudio for audio.
  const CHROMIUM_PATH = process.env.CHROMIUM_PATH ?? '/usr/bin/chromium'

  const browser = await chromium.launch({
    headless: false,
    executablePath: CHROMIUM_PATH,
    args: [
      `--remote-debugging-port=${CDP_PORT}`,
      '--remote-debugging-address=0.0.0.0',
      '--disable-gpu',
      '--no-sandbox',
      '--disable-blink-features=AutomationControlled',
    ],
  })

  const context = await browser.newContext({
    storageState,
    viewport: { width: 1280, height: 720 },
  })
  const page = await context.newPage()

  browser.on('disconnected', () => {
    if (handle) {
      handle.state = 'crashed'
      handle.lastError = 'Browser process disconnected unexpectedly'
    }
  })

  handle = { browser, context, page, state: 'ready' }
}

export async function getPage(): Promise<Page> {
  if (!handle || handle.state === 'crashed') {
    handle = null
    await relaunch()
  }
  return handle!.page
}

export async function getContext(): Promise<BrowserContext> {
  await getPage() // ensure ready
  return handle!.context
}

async function relaunch(): Promise<void> {
  if (handle) {
    handle.state = 'relaunching'
    try { await handle.browser.close() } catch { /* ignore */ }
    handle = null
  }
  try {
    await launchBrowser()
  } catch (err: any) {
    handle = { browser: null as any, context: null as any, page: null as any, state: 'crashed', lastError: err.message }
    throw err
  }
}

export function getBrowserStatus(): { state: BrowserState; cdpPort: number; lastError?: string } {
  return {
    state: handle?.state ?? 'crashed',
    cdpPort: CDP_PORT,
    ...(handle?.lastError ? { lastError: handle.lastError } : {}),
  }
}
