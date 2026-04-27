import { beforeEach, describe, expect, it, vi } from 'vitest'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const mockConnectOverCDP = vi.fn()

vi.mock('playwright', () => ({
  chromium: {
    connectOverCDP: mockConnectOverCDP,
  },
}))

describe('browser lifecycle over CDP', () => {
  beforeEach(() => {
    vi.resetModules()
    vi.clearAllMocks()
    vi.useFakeTimers()
    process.env.CDP_RETRY_DELAYS_MS = '1,1'
    delete process.env.CDP_URL
    delete process.env.CDP_PORT
    delete process.env.BROWSER_BINARY_PATH
    delete process.env.VM_SERVICE_TMPDIR
    delete process.env.TMPDIR
    delete process.env.TMP
    delete process.env.TEMP
  })

  it('falls back to a writable temp directory when TMPDIR is unusable', async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'radiobox-browser-test-'))
    const unwritableTmp = path.join(tempRoot, 'unwritable')
    const fallbackTmp = path.join(tempRoot, 'fallback')

    fs.mkdirSync(unwritableTmp)
    fs.chmodSync(unwritableTmp, 0o555)

    process.env.TMPDIR = unwritableTmp
    process.env.TMP = unwritableTmp
    process.env.TEMP = unwritableTmp
    process.env.VM_SERVICE_TMPDIR = fallbackTmp

    try {
      await import('../../src/browser.js')

      expect(process.env.TMPDIR).toBe(fallbackTmp)
      expect(process.env.TMP).toBe(fallbackTmp)
      expect(process.env.TEMP).toBe(fallbackTmp)
      expect(fs.statSync(fallbackTmp).isDirectory()).toBe(true)
    } finally {
      fs.chmodSync(unwritableTmp, 0o755)
      fs.rmSync(tempRoot, { recursive: true, force: true })
    }
  })

  it('retries connectOverCDP until Chromium becomes reachable', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})

    const probePage = { evaluate: vi.fn(async () => 'probably') }
    const probeContext = {
      newPage: vi.fn(async () => probePage),
      close: vi.fn(async () => {}),
    }
    const servicePage = {}
    const serviceContext = {
      newPage: vi.fn(async () => servicePage),
    }

    const browser = {
      version: vi.fn(() => 'Chromium 130.0.6723.116'),
      newContext: vi.fn()
        .mockResolvedValueOnce(probeContext)
        .mockResolvedValueOnce(serviceContext),
      on: vi.fn(),
    }

    mockConnectOverCDP
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockRejectedValueOnce(new Error('still booting'))
      .mockResolvedValueOnce(browser)

    const { launchBrowser, getBrowserStatus, getPage } = await import('../../src/browser.js')
    const launchPromise = launchBrowser()

    await vi.runAllTimersAsync()
    await launchPromise

    expect(mockConnectOverCDP).toHaveBeenCalledTimes(3)
    expect(browser.version).toHaveBeenCalledTimes(1)
    expect(browser.newContext).toHaveBeenCalledTimes(2)
    expect(await getPage()).toBe(servicePage)
    expect(getBrowserStatus()).toEqual({
      state: 'ready',
      cdpPort: 9222,
      binary: { path: '/usr/bin/chromium', version: 'Chromium 130.0.6723.116' },
    })

    warnSpy.mockRestore()
    errorSpy.mockRestore()
  })

  it('recovers in-process on CDP disconnect', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})

    let disconnectedHandler: (() => void) | undefined

    const probeContext = {
      newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
      close: vi.fn(async () => {}),
    }
    const serviceContext = {
      newPage: vi.fn(async () => ({ url: vi.fn(() => 'https://www.bbc.co.uk/sounds') })),
    }

    const firstBrowser = {
      version: vi.fn(() => 'Chromium 130.0.6723.116'),
      newContext: vi.fn()
        .mockResolvedValueOnce(probeContext)
        .mockResolvedValueOnce(serviceContext),
      on: vi.fn((event: string, callback: () => void) => {
        if (event === 'disconnected') {
          disconnectedHandler = callback
        }
      }),
      close: vi.fn(async () => {}),
    }

    const reconnectProbeContext = {
      newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
      close: vi.fn(async () => {}),
    }
    const reconnectServiceContext = {
      newPage: vi.fn(async () => ({ url: vi.fn(() => 'https://www.bbc.co.uk/sounds') })),
    }
    const secondBrowser = {
      version: vi.fn(() => 'Chromium 131.0.0.0'),
      newContext: vi.fn()
        .mockResolvedValueOnce(reconnectProbeContext)
        .mockResolvedValueOnce(reconnectServiceContext),
      on: vi.fn(),
      close: vi.fn(async () => {}),
    }

    mockConnectOverCDP
      .mockResolvedValueOnce(firstBrowser)
      .mockResolvedValueOnce(secondBrowser)

    const { launchBrowser, getBrowserStatus } = await import('../../src/browser.js')
    await launchBrowser()

    disconnectedHandler?.()
    await vi.runAllTimersAsync()

    expect(mockConnectOverCDP).toHaveBeenCalledTimes(2)
    expect(getBrowserStatus()).toEqual({
      state: 'ready',
      cdpPort: 9222,
      binary: { path: '/usr/bin/chromium', version: 'Chromium 131.0.0.0' },
    })

    warnSpy.mockRestore()
    errorSpy.mockRestore()
  })

  it('marks the browser relaunching on fatal recovery errors and recovers when requested', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})

    const probeContext = {
      newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
      close: vi.fn(async () => {}),
    }
    const serviceContext = {
      newPage: vi.fn(async () => ({ url: vi.fn(() => 'https://www.bbc.co.uk/sounds') })),
    }

    const firstBrowser = {
      version: vi.fn(() => 'Chromium 130.0.6723.116'),
      newContext: vi.fn()
        .mockResolvedValueOnce(probeContext)
        .mockResolvedValueOnce(serviceContext),
      on: vi.fn(),
      close: vi.fn(async () => {}),
    }

    const reconnectProbeContext = {
      newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
      close: vi.fn(async () => {}),
    }
    const reconnectServiceContext = {
      newPage: vi.fn(async () => ({ url: vi.fn(() => 'https://www.bbc.co.uk/sounds') })),
    }
    const secondBrowser = {
      version: vi.fn(() => 'Chromium 132.0.0.0'),
      newContext: vi.fn()
        .mockResolvedValueOnce(reconnectProbeContext)
        .mockResolvedValueOnce(reconnectServiceContext),
      on: vi.fn(),
      close: vi.fn(async () => {}),
    }

    mockConnectOverCDP
      .mockResolvedValueOnce(firstBrowser)
      .mockResolvedValueOnce(secondBrowser)

    const { launchBrowser, getBrowserStatus, maybeScheduleBrowserRecovery, scheduleBrowserRecoveryExit } = await import('../../src/browser.js')
    await launchBrowser()

    expect(
      maybeScheduleBrowserRecovery(new Error('page.goto: net::ERR_NETWORK_CHANGED at https://www.bbc.co.uk/sounds/search?q=The%20Archers'))
    ).toBe('Browser session lost during BBC recovery; restarting vm-service')

    expect(getBrowserStatus().state).toBe('relaunching')
    expect(getBrowserStatus().lastError).toMatch(/ERR_NETWORK_CHANGED/)

    scheduleBrowserRecoveryExit()

    await vi.runAllTimersAsync()

    expect(getBrowserStatus()).toEqual({
      state: 'ready',
      cdpPort: 9222,
      binary: { path: '/usr/bin/chromium', version: 'Chromium 132.0.0.0' },
    })

    warnSpy.mockRestore()
    errorSpy.mockRestore()
  })
})