import { chromium, Browser, BrowserContext, Page } from 'playwright'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'

const STORAGE_STATE_PATH = process.env.STORAGE_STATE_PATH ?? 'bbc-storage-state.json'
const CDP_PORT = parseInt(process.env.CDP_PORT ?? '9222', 10)

// Fixed runtime: host-provided system Chromium, not Playwright's bundled builds.
// Debian arm64 exposes this as /usr/bin/chromium; Ubuntu 24.04 Multipass
// typically exposes the snap-backed wrapper as /snap/bin/chromium.
const DEFAULT_CHROMIUM_BINARY = '/usr/bin/chromium'
const CHROMIUM_BINARY = process.env.CHROMIUM_BINARY ?? DEFAULT_CHROMIUM_BINARY

export type BrowserState = 'starting' | 'ready' | 'crashed' | 'relaunching'

interface BrowserHandle {
  browser: Browser
  context: BrowserContext
  page: Page
  state: BrowserState
  binary: { path: string; version: string }
  lastError?: string
}

let handle: BrowserHandle | null = null

function assertBinaryReady(): string {
  try {
    fs.accessSync(CHROMIUM_BINARY, fs.constants.X_OK)
  } catch {
    console.error(`Fatal: browser binary not found or not executable: ${CHROMIUM_BINARY}`)
    console.error(
      'Set CHROMIUM_BINARY to a valid Chromium executable (for example /snap/bin/chromium on Ubuntu 24.04 Multipass) or install Debian\'s /usr/bin/chromium.'
    )
    process.exit(1)
  }
  const raw = execFileSync(CHROMIUM_BINARY, ['--version'], { encoding: 'utf8' }).trim()
  return raw // e.g. "Chromium 147.0.7727.55"
}

export async function launchBrowser(): Promise<void> {
  const version = assertBinaryReady()
  const storageState = fs.existsSync(STORAGE_STATE_PATH) ? STORAGE_STATE_PATH : undefined

  const browser = await chromium.launch({
    headless: false,
    executablePath: CHROMIUM_BINARY,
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
    // Relaunching Playwright in-process can lose the original display/runtime
    // wrapper context on the VM. Exit and let systemd restart the whole unit.
    setTimeout(() => process.exit(1), 0)
  })

  handle = { browser, context, page, state: 'ready', binary: { path: CHROMIUM_BINARY, version } }

  // Codec sanity probe — warn if AAC support has regressed after an apt upgrade.
  const aacSupport = await page.evaluate<string>(
    `document.createElement('video').canPlayType('audio/mp4; codecs="mp4a.40.2"')`
  )
  if (aacSupport !== 'probably') {
    console.warn(
      `[vm-service] WARNING: ${CHROMIUM_BINARY} canPlayType('audio/mp4; codecs="mp4a.40.2"') returned "${aacSupport}" (expected "probably"). ` +
      'BBC live HLS playback may fail. Check codec packages after recent apt upgrades.'
    )
  }
}

export async function getPage(): Promise<Page> {
  if (!handle) throw new Error('Browser is not initialized')
  if (handle.state === 'crashed') {
    throw new Error('Browser crashed; service restart in progress')
  }
  return handle!.page
}

export async function getContext(): Promise<BrowserContext> {
  await getPage() // ensure ready
  return handle!.context
}

export function getBrowserStatus(): {
  state: BrowserState
  cdpPort: number
  binary: { path: string; version: string }
  lastError?: string
} {
  return {
    state: handle?.state ?? 'crashed',
    cdpPort: CDP_PORT,
    binary: handle?.binary ?? { path: CHROMIUM_BINARY, version: 'unknown' },
    ...(handle?.lastError ? { lastError: handle.lastError } : {}),
  }
}
