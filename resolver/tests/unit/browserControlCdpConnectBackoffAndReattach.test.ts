/**
 * browser-control: the resolver reaches Chromium only over CDP.
 *
 * - While Chromium is still booting, connectOverCDP is retried with the
 *   default 0.5/1/2/4/8/16 s doubling back-off (~30 s, overridable through
 *   CDP_RETRY_DELAYS_MS) and launch succeeds without exiting once CDP binds.
 * - A freshly started resolver (the state after `systemctl restart
 *   radiobox-resolver`) attaches to the already-running Chromium over CDP,
 *   launches no Chromium of its own, and opens a fresh context loaded from
 *   the saved storage state.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const { mockConnectOverCDP, mockLaunch, mockLaunchPersistentContext, mockLaunchServer } = vi.hoisted(() => ({
  mockConnectOverCDP: vi.fn(),
  mockLaunch: vi.fn(),
  mockLaunchPersistentContext: vi.fn(),
  mockLaunchServer: vi.fn(),
}))

vi.mock('playwright', () => ({
  chromium: {
    connectOverCDP: mockConnectOverCDP,
    launch: mockLaunch,
    launchPersistentContext: mockLaunchPersistentContext,
    launchServer: mockLaunchServer,
  },
}))

function fakeBrowser() {
  const servicePage = { url: vi.fn(() => 'https://www.bbc.co.uk/sounds') }
  const probeContext = {
    newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
    close: vi.fn(async () => {}),
  }
  const serviceContext = { newPage: vi.fn(async () => servicePage), close: vi.fn(async () => {}) }
  const browser = {
    version: vi.fn(() => 'Chromium 130.0.6723.116'),
    newContext: vi.fn()
      .mockResolvedValueOnce(probeContext)
      .mockResolvedValueOnce(serviceContext),
    on: vi.fn(),
    close: vi.fn(async () => {}),
  }
  return { browser, servicePage, serviceContext }
}

let exitSpy: ReturnType<typeof vi.spyOn>
let tempRoot: string

beforeEach(() => {
  vi.resetModules()
  vi.clearAllMocks()
  vi.useFakeTimers()
  vi.spyOn(console, 'warn').mockImplementation(() => {})
  vi.spyOn(console, 'error').mockImplementation(() => {})
  vi.spyOn(console, 'info').mockImplementation(() => {})
  exitSpy = vi.spyOn(process, 'exit').mockImplementation((() => {
    throw new Error('process.exit called')
  }) as never)
  delete process.env.CDP_RETRY_DELAYS_MS
  delete process.env.CDP_URL
  delete process.env.CDP_PORT
  tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'cdp-backoff-'))
  process.env.STORAGE_STATE_PATH = path.join(tempRoot, 'bbc-storage-state.json')
})

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  delete process.env.CDP_RETRY_DELAYS_MS
  delete process.env.STORAGE_STATE_PATH
  fs.rmSync(tempRoot, { recursive: true, force: true })
})

/** Advance fake time by `ms` and report connect attempts so far. */
async function attemptsAfter(ms: number): Promise<number> {
  await vi.advanceTimersByTimeAsync(ms)
  return mockConnectOverCDP.mock.calls.length
}

describe('CDP connect back-off while Chromium boots', () => {
  // spec: browser-control/resolver-retries-cdp-connection-while-chromium-is-still-booting
  it('retries with the default 0.5/1/2/4/8/16 s back-off and launches without exiting once CDP binds', async () => {
    const { browser, servicePage } = fakeBrowser()
    for (let i = 0; i < 6; i += 1) mockConnectOverCDP.mockRejectedValueOnce(new Error('ECONNREFUSED 127.0.0.1:9222'))
    mockConnectOverCDP.mockResolvedValueOnce(browser)

    const { launchBrowser, getBrowserStatus, getPage } = await import('../../src/browser.js')
    let settled = false
    const launch = launchBrowser().finally(() => { settled = true })

    expect(await attemptsAfter(0)).toBe(1)
    let elapsed = 0
    for (const delay of [500, 1000, 2000, 4000, 8000, 16000]) {
      const before = mockConnectOverCDP.mock.calls.length
      expect(await attemptsAfter(delay - 1)).toBe(before)
      expect(await attemptsAfter(1)).toBe(before + 1)
      elapsed += delay
    }
    expect(elapsed).toBe(31500)

    await launch
    expect(settled).toBe(true)
    expect(mockConnectOverCDP).toHaveBeenCalledTimes(7)
    expect(exitSpy).not.toHaveBeenCalled()
    expect(getBrowserStatus().state).toBe('ready')
    expect(await getPage()).toBe(servicePage)
  })

  // spec: browser-control/resolver-retries-cdp-connection-while-chromium-is-still-booting
  it('the back-off is bounded: after the last default delay the launch fails instead of retrying forever', async () => {
    mockConnectOverCDP.mockRejectedValue(new Error('ECONNREFUSED 127.0.0.1:9222'))
    const { launchBrowser } = await import('../../src/browser.js')
    const launch = launchBrowser()
    const outcome = launch.then(() => null, (e: Error) => e)

    await vi.advanceTimersByTimeAsync(31500)
    const err = await outcome
    expect(err?.message).toMatch(/Failed to connect to Chromium CDP/)
    expect(mockConnectOverCDP).toHaveBeenCalledTimes(7)
    await vi.advanceTimersByTimeAsync(60000)
    expect(mockConnectOverCDP).toHaveBeenCalledTimes(7)
  })

  // spec: browser-control/resolver-retries-cdp-connection-while-chromium-is-still-booting
  it('CDP_RETRY_DELAYS_MS overrides the default delays', async () => {
    process.env.CDP_RETRY_DELAYS_MS = '10,20'
    const { browser } = fakeBrowser()
    mockConnectOverCDP
      .mockRejectedValueOnce(new Error('booting'))
      .mockRejectedValueOnce(new Error('booting'))
      .mockResolvedValueOnce(browser)

    const { launchBrowser, getBrowserStatus } = await import('../../src/browser.js')
    const launch = launchBrowser()
    expect(await attemptsAfter(0)).toBe(1)
    expect(await attemptsAfter(9)).toBe(1)
    expect(await attemptsAfter(1)).toBe(2)
    expect(await attemptsAfter(19)).toBe(2)
    expect(await attemptsAfter(1)).toBe(3)
    await launch
    expect(getBrowserStatus().state).toBe('ready')
    expect(exitSpy).not.toHaveBeenCalled()
  })
})

describe('a restarted resolver re-attaches to the running Chromium', () => {
  // spec: browser-control/resolver-restart-leaves-chromium-running
  it('connects over CDP, launches no Chromium, and opens a fresh context from the saved storage state', async () => {
    fs.writeFileSync(process.env.STORAGE_STATE_PATH!, JSON.stringify({ cookies: [], origins: [] }))
    const { browser, servicePage } = fakeBrowser()
    mockConnectOverCDP.mockResolvedValueOnce(browser)

    // A fresh module instance is the new resolver process after the restart.
    const { launchBrowser, getPage } = await import('../../src/browser.js')
    await launchBrowser()

    expect(mockConnectOverCDP).toHaveBeenCalledTimes(1)
    expect(mockConnectOverCDP).toHaveBeenCalledWith('http://127.0.0.1:9222')
    expect(mockLaunch).not.toHaveBeenCalled()
    expect(mockLaunchPersistentContext).not.toHaveBeenCalled()
    expect(mockLaunchServer).not.toHaveBeenCalled()
    expect(browser.close).not.toHaveBeenCalled()

    // The service context is newly created (not an existing one reused) and
    // carries the BBC ID session from the storage-state file.
    const serviceContextCall = browser.newContext.mock.calls[1]
    expect(serviceContextCall[0]).toMatchObject({ storageState: process.env.STORAGE_STATE_PATH })
    expect(await getPage()).toBe(servicePage)
  })
})
