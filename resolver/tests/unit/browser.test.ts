import { beforeEach, describe, expect, it, vi } from 'vitest'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const mockConnectOverCDP = vi.fn()
const mockLaunch = vi.fn()
const mockLaunchPersistentContext = vi.fn()
const mockLaunchServer = vi.fn()

vi.mock('playwright', () => ({
  chromium: {
    connectOverCDP: mockConnectOverCDP,
    launch: mockLaunch,
    launchPersistentContext: mockLaunchPersistentContext,
    launchServer: mockLaunchServer,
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
    delete process.env.RESOLVER_TMPDIR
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
    process.env.RESOLVER_TMPDIR = fallbackTmp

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
    ).toBe('Browser session lost during BBC recovery; restarting resolver')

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

  it('logs exactly one console.error per browser crash', async () => {
    // markBrowserCrashed is the only console.error emitter in browser.ts, so a
    // duplicated log line here double-counts every crash in Loki. One crash =>
    // exactly one error line.
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const infoSpy = vi.spyOn(console, 'info').mockImplementation(() => {})
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})

    // One retry delay => two connect attempts per recovery attempt.
    process.env.CDP_RETRY_DELAYS_MS = '1'

    let disconnectedHandler: (() => void) | undefined

    const makeBrowser = (version: string, on: ReturnType<typeof vi.fn>) => ({
      version: vi.fn(() => version),
      newContext: vi.fn()
        .mockResolvedValueOnce({
          newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => 'probably') })),
          close: vi.fn(async () => {}),
        })
        .mockResolvedValueOnce({
          newPage: vi.fn(async () => ({ url: vi.fn(() => 'https://www.bbc.co.uk/sounds') })),
        }),
      on,
      close: vi.fn(async () => {}),
    })

    const firstBrowser = makeBrowser(
      'Chromium 130.0.6723.116',
      vi.fn((event: string, callback: () => void) => {
        if (event === 'disconnected') {
          disconnectedHandler = callback
        }
      }),
    )
    const secondBrowser = makeBrowser('Chromium 133.0.0.0', vi.fn())

    mockConnectOverCDP
      .mockResolvedValueOnce(firstBrowser)
      // One failed recovery attempt (both CDP attempts reject) => one crash.
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockResolvedValueOnce(secondBrowser)

    const { launchBrowser, getBrowserStatus } = await import('../../src/browser.js')
    await launchBrowser()

    expect(errorSpy).not.toHaveBeenCalled()

    disconnectedHandler?.()
    await vi.runAllTimersAsync()

    expect(getBrowserStatus().state).toBe('ready')
    expect(errorSpy).toHaveBeenCalledTimes(1)
    expect(errorSpy.mock.calls[0][0]).toMatch(/^\[resolver\] Failed to connect to Chromium CDP/)

    warnSpy.mockRestore()
    infoSpy.mockRestore()
    errorSpy.mockRestore()
  })
})

describe('browser-control startup and recovery over CDP', () => {
  const makeBrowser = (version: string, aacSupport = 'probably', pageMarker: object = {}) => {
    let disconnectedHandler: (() => void) | undefined
    const browser = {
      version: vi.fn(() => version),
      newContext: vi.fn()
        .mockResolvedValueOnce({
          newPage: vi.fn(async () => ({ evaluate: vi.fn(async () => aacSupport) })),
          close: vi.fn(async () => {}),
        })
        .mockResolvedValueOnce({ newPage: vi.fn(async () => pageMarker) }),
      on: vi.fn((event: string, callback: () => void) => {
        if (event === 'disconnected') {
          disconnectedHandler = callback
        }
      }),
      close: vi.fn(async () => {}),
    }
    return { browser, disconnect: () => disconnectedHandler?.() }
  }

  beforeEach(() => {
    vi.resetModules()
    vi.clearAllMocks()
    vi.useFakeTimers()
    process.env.CDP_RETRY_DELAYS_MS = '1,1'
    delete process.env.CDP_URL
    delete process.env.CDP_PORT
    delete process.env.BROWSER_BINARY_PATH
    delete process.env.STORAGE_STATE_PATH
  })

  // spec: browser-control/resolver-connects-to-a-pre-existing-chromium-at-startup
  it('connects to a pre-existing Chromium at 127.0.0.1:9222 without launching one', async () => {
    const servicePage = {}
    const { browser } = makeBrowser('Chromium 130.0.6723.116', 'probably', servicePage)
    mockConnectOverCDP.mockResolvedValueOnce(browser)

    const { launchBrowser, getPage, getBrowserStatus } = await import('../../src/browser.js')
    await launchBrowser()

    expect(mockConnectOverCDP).toHaveBeenCalledTimes(1)
    expect(mockConnectOverCDP).toHaveBeenCalledWith('http://127.0.0.1:9222')
    expect(await getPage()).toBe(servicePage)
    expect(getBrowserStatus().state).toBe('ready')
    expect(mockLaunch).not.toHaveBeenCalled()
    expect(mockLaunchPersistentContext).not.toHaveBeenCalled()
    expect(mockLaunchServer).not.toHaveBeenCalled()
  })

  // spec: browser-control/codec-probe-on-connect-logs-a-warning-if-aac-support-regresses
  it('warns with the canPlayType result when AAC support regresses and keeps operating', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const exitSpy = vi.spyOn(process, 'exit').mockImplementation((() => undefined) as never)
    const servicePage = {}
    const { browser } = makeBrowser('Chromium 130.0.6723.116', 'maybe', servicePage)
    mockConnectOverCDP.mockResolvedValueOnce(browser)

    const { launchBrowser, getPage, getBrowserStatus } = await import('../../src/browser.js')
    await launchBrowser()

    const warnings = warnSpy.mock.calls.map((call) => String(call[0]))
    const aacWarning = warnings.find((line) => line.includes('mp4a.40.2'))
    expect(aacWarning).toBeDefined()
    expect(aacWarning).toContain('returned "maybe"')
    expect(aacWarning).toContain('expected "probably"')
    expect(exitSpy).not.toHaveBeenCalled()
    expect(getBrowserStatus().state).toBe('ready')
    expect(await getPage()).toBe(servicePage)

    warnSpy.mockRestore()
    exitSpy.mockRestore()
  })

  // spec: browser-control/restore-session-from-saved-storage-state
  it('restores the session from a saved storage state file at startup', async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'radiobox-storage-state-'))
    const statePath = path.join(tempRoot, 'bbc-storage-state.json')
    fs.writeFileSync(statePath, JSON.stringify({ cookies: [], origins: [] }))
    process.env.STORAGE_STATE_PATH = statePath

    try {
      const { browser } = makeBrowser('Chromium 130.0.6723.116')
      mockConnectOverCDP.mockResolvedValueOnce(browser)

      const { launchBrowser } = await import('../../src/browser.js')
      const { initAuthState, getAuthState } = await import('../../src/auth.js')
      await launchBrowser()
      initAuthState()

      expect(browser.newContext).toHaveBeenCalledTimes(2)
      expect(browser.newContext.mock.calls[1][0]).toMatchObject({ storageState: statePath })
      expect(getAuthState()).toBe('authenticated')
    } finally {
      fs.rmSync(tempRoot, { recursive: true, force: true })
    }
  })

  // spec: browser-control/cdp-disconnect-causes-the-resolver-to-recover-in-process
  it('recovers in-process after a CDP disconnect and serves later calls from the new Chromium', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})
    const infoSpy = vi.spyOn(console, 'info').mockImplementation(() => {})
    const exitSpy = vi.spyOn(process, 'exit').mockImplementation((() => undefined) as never)

    const first = makeBrowser('Chromium 130.0.6723.116', 'probably', { id: 'first' })
    const recoveredPage = { id: 'recovered' }
    const second = makeBrowser('Chromium 131.0.0.0', 'probably', recoveredPage)
    mockConnectOverCDP
      .mockResolvedValueOnce(first.browser)
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockRejectedValueOnce(new Error('connect refused'))
      .mockResolvedValueOnce(second.browser)

    const { launchBrowser, getPage, getBrowserStatus } = await import('../../src/browser.js')
    await launchBrowser()

    first.disconnect()
    expect(getBrowserStatus().state).toBe('relaunching')
    await expect(getPage()).rejects.toThrow(/relaunch in progress/)

    await vi.runAllTimersAsync()

    expect(exitSpy).not.toHaveBeenCalled()
    expect(getBrowserStatus().state).toBe('ready')
    expect(await getPage()).toBe(recoveredPage)

    warnSpy.mockRestore()
    errorSpy.mockRestore()
    infoSpy.mockRestore()
    exitSpy.mockRestore()
  })
})
