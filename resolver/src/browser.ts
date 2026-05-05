import './configureTempDir.js'
import { chromium, Browser, BrowserContext, Page } from 'playwright'
import fs from 'node:fs'

const STORAGE_STATE_PATH = process.env.STORAGE_STATE_PATH ?? '/app/bbc-storage-state.json'
const CONFIGURED_CDP_PORT = parseInt(process.env.CDP_PORT ?? '9222', 10)
const CDP_URL = process.env.CDP_URL ?? `http://127.0.0.1:${CONFIGURED_CDP_PORT}`
const DEFAULT_BROWSER_BINARY_PATH = '/usr/bin/chromium'
const BROWSER_BINARY_PATH = process.env.BROWSER_BINARY_PATH ?? DEFAULT_BROWSER_BINARY_PATH
const CDP_RETRY_DELAYS_MS = (process.env.CDP_RETRY_DELAYS_MS ?? '500,1000,2000,4000,8000,16000')
  .split(',')
  .map((value) => parseInt(value.trim(), 10))
  .filter((value) => Number.isFinite(value) && value > 0)
const BROWSER_RECOVERY_RETRY_DELAY_MS = parseInt(process.env.BROWSER_RECOVERY_RETRY_DELAY_MS ?? '1000', 10)
const FATAL_BROWSER_ERROR_PATTERNS = [
  /Execution context was destroyed/i,
  /Target page, context or browser has been closed/i,
  /net::ERR_NETWORK_CHANGED/i,
  /net::ERR_TOO_MANY_REDIRECTS/i,
]

const CDP_PORT = (() => {
  try {
    const parsed = new URL(CDP_URL)
    if (parsed.port) {
      return parseInt(parsed.port, 10)
    }
    return parsed.protocol === 'https:' ? 443 : 80
  } catch {
    return CONFIGURED_CDP_PORT
  }
})()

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
let recoveryPromise: Promise<void> | null = null

function formatError(error: unknown): string {
  if (error instanceof Error) {
    return error.message
  }
  return String(error)
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

async function connectBrowserWithRetry(): Promise<Browser> {
  let lastError: unknown

  for (let attempt = 0; attempt <= CDP_RETRY_DELAYS_MS.length; attempt += 1) {
    try {
      return await chromium.connectOverCDP(CDP_URL)
    } catch (error) {
      lastError = error

      if (attempt === CDP_RETRY_DELAYS_MS.length) {
        break
      }

      const delayMs = CDP_RETRY_DELAYS_MS[attempt]
      console.warn(
        `[resolver] CDP connect attempt ${attempt + 1} to ${CDP_URL} failed: ${formatError(error)}. Retrying in ${delayMs}ms.`
      )
      await sleep(delayMs)
    }
  }

  throw new Error(`Failed to connect to Chromium CDP at ${CDP_URL}: ${formatError(lastError)}`)
}

async function warnIfCodecSupportRegressed(browser: Browser): Promise<void> {
  const probeContext = await browser.newContext({ viewport: { width: 1280, height: 720 } })

  try {
    const probePage = await probeContext.newPage()
    const aacSupport = await probePage.evaluate<string>(
      `document.createElement('video').canPlayType('audio/mp4; codecs="mp4a.40.2"')`
    )

    if (aacSupport !== 'probably') {
      console.warn(
        `[resolver] WARNING: ${BROWSER_BINARY_PATH} canPlayType('audio/mp4; codecs="mp4a.40.2"') returned "${aacSupport}" ` +
        '(expected "probably"). BBC live HLS playback may fail. Check codec packages in the Chromium container image.'
      )
    }
  } catch (error) {
    console.warn(`[resolver] WARNING: AAC codec probe failed after CDP connect: ${formatError(error)}`)
  } finally {
    await probeContext.close().catch(() => {})
  }
}

function markBrowserCrashed(reason: string): void {
  if (handle) {
    handle.state = 'crashed'
    handle.lastError = reason
  }

  console.error(`[resolver] ${reason}`)
  console.error(`[resolver] ${reason}`)
}

function markBrowserRelaunching(reason: string): void {
  if (handle) {
    handle.state = 'relaunching'
    handle.lastError = reason
  }

  console.warn(`[resolver] ${reason}`)
}

async function closeExistingHandle(): Promise<void> {
  const current = handle
  if (!current) {
    return
  }

  if (typeof (current.context as any).close === 'function') {
    await current.context.close().catch(() => {})
  }

  if (typeof (current.browser as any).close === 'function') {
    await current.browser.close().catch(() => {})
  }
}

async function createBrowserHandle(onDisconnected: () => void): Promise<BrowserHandle> {
  const browser = await connectBrowserWithRetry()
  const version = browser.version()
  const storageState = fs.existsSync(STORAGE_STATE_PATH) ? STORAGE_STATE_PATH : undefined

  await warnIfCodecSupportRegressed(browser)

  const context = await browser.newContext({
    storageState,
    viewport: { width: 1280, height: 720 },
    locale: 'en-GB',
    timezoneId: 'Europe/London',
  })
  const page = await context.newPage()

  browser.on('disconnected', onDisconnected)

  return {
    browser,
    context,
    page,
    state: 'ready',
    binary: { path: BROWSER_BINARY_PATH, version },
  }
}

function scheduleBrowserRecovery(reason: string): void {
  if (recoveryPromise) {
    return
  }

  markBrowserRelaunching(reason)

  recoveryPromise = (async () => {
    while (true) {
      try {
        await closeExistingHandle()
        const next = await createBrowserHandle(() => {
          scheduleBrowserRecovery(`CDP connection to Chromium at ${CDP_URL} disconnected unexpectedly`)
        })
        handle = next
        console.info(`[resolver] Recovered Chromium CDP session at ${CDP_URL}`)
        return
      } catch (error) {
        markBrowserCrashed(formatError(error))
        await sleep(BROWSER_RECOVERY_RETRY_DELAY_MS)
        markBrowserRelaunching(`Retrying Chromium CDP recovery at ${CDP_URL}`)
      }
    }
  })().finally(() => {
    recoveryPromise = null
  })
}

export function maybeScheduleBrowserRecovery(error: unknown): string | null {
  const message = formatError(error)

  if (!FATAL_BROWSER_ERROR_PATTERNS.some((pattern) => pattern.test(message))) {
    return null
  }

  markBrowserRelaunching(`Browser session became unhealthy after Chromium reconnect: ${message}`)
  return 'Browser session lost during BBC recovery; restarting resolver'
}

export function scheduleBrowserRecoveryExit(): void {
  scheduleBrowserRecovery('Recovering browser session after a fatal request-time error')
}

export async function launchBrowser(): Promise<void> {
  handle = await createBrowserHandle(() => {
    scheduleBrowserRecovery(`CDP connection to Chromium at ${CDP_URL} disconnected unexpectedly`)
  })
}

export async function getPage(): Promise<Page> {
  if (!handle) throw new Error('Browser is not initialized')
  if (handle.state === 'relaunching') {
    throw new Error('Browser relaunch in progress; retry shortly')
  }
  if (handle.state === 'crashed') {
    throw new Error('Browser crashed; recovery in progress')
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
    binary: handle?.binary ?? { path: BROWSER_BINARY_PATH, version: 'unknown' },
    ...(handle?.lastError ? { lastError: handle.lastError } : {}),
  }
}
