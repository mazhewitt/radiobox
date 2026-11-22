import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync, mkdtempSync, rmSync } from 'node:fs'
import { join } from 'node:path'
import { CatalogRefresher } from '../../src/catalog/refresher.js'

const FIXTURE_PATH = join(__dirname, 'fixtures', 'podcasts-directory.json')
const fixtureRaw = readFileSync(FIXTURE_PATH, 'utf8')

const BASE = '2026-01-01T00:00:00Z'

let tmpDir: string
let snapshotPath: string

beforeEach(() => {
  tmpDir = mkdtempSync('/tmp/catalog-refresher-test-')
  snapshotPath = join(tmpDir, 'catalog-snapshot.json')
  vi.useFakeTimers()
  vi.setSystemTime(new Date(BASE))
})

afterEach(() => {
  vi.setSystemTime(new Date(BASE))
  vi.restoreAllMocks()
  rmSync(tmpDir, { recursive: true, force: true })
})

describe('CatalogRefresher', () => {
  it('warm-from-fixture populates entries', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()

    expect(refresher.entries().size).toBe(17)
    expect(refresher.getSource()).toBe('network')
  })

  it('tick before 24h does not fetch', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()

     // Advance 1 hour — still within the 24h threshold
    vi.setSystemTime(new Date(Date.now() + 60 * 60 * 1000))

    await (refresher as any).tick()

     // fetchImpl was called once by warm; tick was a no-op
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  // spec: podcasts/periodic-refresh-is-daily-and-failure-tolerant
  it('tick after 24h does fetch', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()

     // Arm fetchImpl for the tick call
    fetchImpl.mockResolvedValueOnce(new Response(fixtureRaw, { status: 200 }))

     // Advance 25 hours — past the 24h threshold
    vi.setSystemTime(new Date(Date.now() + 25 * 60 * 60 * 1000))

    await (refresher as any).tick()

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(refresher.entries().size).toBe(17)
  })

  // spec: podcasts/periodic-refresh-is-daily-and-failure-tolerant
  it('failed tick keeps prior entries', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()
    expect(refresher.entries().size).toBe(17)

     // Arm fetchImpl to fail for the tick call
    fetchImpl.mockRejectedValueOnce(new Error('down'))

     // Advance 25 hours — past the 24h threshold
    vi.setSystemTime(new Date(Date.now() + 25 * 60 * 60 * 1000))

    await (refresher as any).tick()

    expect(refresher.entries().size).toBe(17)
    expect(logger.warn).toHaveBeenCalled()
  })

  it('degraded warm retries quickly and recovers without waiting for the hourly tick', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    // warm: network down, no snapshot → empty catalog
    const fetchImpl = vi.fn().mockRejectedValueOnce(new Error('tunnel not up'))

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()
    expect(refresher.entries().size).toBe(0)
    expect(refresher.getSource()).toBe('empty')

    // Network comes back for the retry
    fetchImpl.mockResolvedValueOnce(new Response(fixtureRaw, { status: 200 }))

    refresher.start()
    await vi.advanceTimersByTimeAsync(60 * 1000)

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(refresher.entries().size).toBe(17)
    expect(refresher.getSource()).toBe('network')
  })

  // spec: podcasts/periodic-refresh-is-daily-and-failure-tolerant
  it('degraded retry keeps retrying on failure and recovers on a later window', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn()
      .mockRejectedValueOnce(new Error('tunnel not up')) // warm
      .mockRejectedValueOnce(new Error('still down'))    // first retry

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()
    refresher.start()

    await vi.advanceTimersByTimeAsync(60 * 1000)
    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(refresher.entries().size).toBe(0)

    fetchImpl.mockResolvedValueOnce(new Response(fixtureRaw, { status: 200 }))
    await vi.advanceTimersByTimeAsync(60 * 1000)

    expect(fetchImpl).toHaveBeenCalledTimes(3)
    expect(refresher.entries().size).toBe(17)
    expect(refresher.getSource()).toBe('network')
  })

  it('healthy warm does not use the fast retry cadence', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()
    refresher.start()

    // Well past the degraded-retry window, well short of the hourly tick
    await vi.advanceTimersByTimeAsync(10 * 60 * 1000)

    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })

  it('replaces entries in place so the setCatalogCache reference stays live across a tick', async () => {
    const logger = { warn: vi.fn(), info: vi.fn() }
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      new Response(fixtureRaw, { status: 200 }),
    )

    const refresher = new CatalogRefresher(logger, {
      fetchImpl,
      snapshotPath,
      url: 'http://test.invalid',
    })

    await refresher.warm()

    // Capture the reference exactly as index.ts hands it to setCatalogCache() — once.
    const liveRef = refresher.entries()
    expect(liveRef.size).toBe(17)
    expect(liveRef.has('b006qykl')).toBe(true)

    // A later tick fetches a DIFFERENT directory (one new show).
    const nextRaw = JSON.stringify({
      podcasts: [
        {
          title: 'Brand New Show',
          shortTitle: 'b0newshow',
          feedUrl: 'https://podcasts.files.bbci.co.uk/b0newshow.rss',
          networkId: 'radio4',
          lastPublishDate: '2026-07-01T00:00:00+0100',
        },
      ],
    })
    fetchImpl.mockResolvedValueOnce(new Response(nextRaw, { status: 200 }))
    vi.setSystemTime(new Date(Date.now() + 25 * 60 * 60 * 1000))

    await (refresher as any).tick()

    // The SAME captured reference now reflects the new catalog — no re-wiring.
    expect(liveRef).toBe(refresher.entries())
    expect(liveRef.size).toBe(1)
    expect(liveRef.has('b0newshow')).toBe(true)
    expect(liveRef.has('b006qykl')).toBe(false)
  })
})
