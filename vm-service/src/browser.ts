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
}

let handle: BrowserHandle | null = null

export async function launchBrowser(): Promise<void> {
  const storageState = fs.existsSync(STORAGE_STATE_PATH) ? STORAGE_STATE_PATH : undefined

  const browser = await chromium.launch({
    headless: true,
    args: [`--remote-debugging-port=${CDP_PORT}`, '--remote-debugging-address=0.0.0.0'],
  })

  const context = await browser.newContext({ storageState })
  const page = await context.newPage()

  browser.on('disconnected', () => {
    if (handle) handle.state = 'crashed'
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
  await launchBrowser()
}

export function getBrowserStatus(): { state: BrowserState; cdpPort: number } {
  return {
    state: handle?.state ?? 'crashed',
    cdpPort: CDP_PORT,
  }
}
