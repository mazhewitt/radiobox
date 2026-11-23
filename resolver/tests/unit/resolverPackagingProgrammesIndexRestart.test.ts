import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { writeFileSync, readFileSync, mkdtempSync, rmSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import { ProgrammesIndexRefresher } from '../../src/catalog/programmesCrawler.js'

// Restart behaviour of the programmes A–Z index across the snapshot mount:
// a prior successful crawl's snapshot carries a restart with bbc.co.uk down,
// and a virgin host's seeded-empty snapshot reports honestly and re-crawls.

const BASE = 'http://az.test.invalid/programmes'
const NOW = '2026-01-01T00:00:00Z'

let tmpDir: string
let snapshotPath: string

function makeLogger() {
  return { warn: vi.fn(), info: vi.fn() }
}

function radioRow(pid: string, title: string) {
  return {
    title: `${title}, Inverted`,
    programme: {
      pid,
      title,
      type: 'brand',
      ownership: { service: { id: 'bbc_radio_four', type: 'radio' } },
      first_broadcast_date: '2020-01-01T00:00:00Z',
    },
  }
}

function pageBody(rows: unknown[]): string {
  return JSON.stringify({ atoz: { page: 1, limit: 30, total: rows.length, offset: 0, tleo_titles: rows } })
}

function infoLines(logger: ReturnType<typeof makeLogger>): string[] {
  return logger.info.mock.calls.map((c) => String(c[0]))
}

async function untilTrue(cond: () => boolean): Promise<void> {
  for (let i = 0; i < 1_000 && !cond(); i++) {
    await vi.advanceTimersByTimeAsync(1)
  }
  expect(cond()).toBe(true)
}

beforeEach(() => {
  tmpDir = mkdtempSync('/tmp/programmes-restart-test-')
  snapshotPath = join(tmpDir, 'programmes-index-snapshot.json')
  vi.useFakeTimers()
  vi.setSystemTime(new Date(NOW))
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.useRealTimers()
  rmSync(tmpDir, { recursive: true, force: true })
})

describe('programmes index across a resolver restart', () => {
  // spec: resolver-packaging/programmes-index-survives-a-restart-with-the-crawl-unavailable
  it('a restart with bbc.co.uk unreachable warms the full prior index from the snapshot and serves it while the crawl runs in the background', async () => {
    // First start: the crawl succeeds and writes the snapshot through the mount.
    const firstLogger = makeLogger()
    const goodFetch = vi.fn(async () =>
      new Response(
        pageBody([radioRow('b0one', 'Show One'), radioRow('b0two', 'Show Two'), radioRow('b0three', 'Show Three')]),
        { status: 200 },
      ),
    )
    const first = new ProgrammesIndexRefresher(firstLogger, {
      fetchImpl: goodFetch as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })
    await first.warm()
    first.start()
    await untilTrue(() => first.getSource() === 'network')
    expect(first.entries().size).toBe(3)
    expect(existsSync(snapshotPath)).toBe(true)
    vi.clearAllTimers()

    // Restart: bbc.co.uk is unreachable. Each fetch hangs (a connect that
    // never completes) until the test fails it, so the crawl that startup
    // kicks off can be observed in flight.
    const logger = makeLogger()
    const snapshotBefore = readFileSync(snapshotPath, 'utf8')
    const hanging: Array<(err: Error) => void> = []
    const deadFetch = vi.fn(
      () =>
        new Promise<Response>((_resolve, reject) => {
          hanging.push(reject)
        }),
    )
    const second = new ProgrammesIndexRefresher(logger, {
      fetchImpl: deadFetch as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    // The startup sequence index.ts runs before app.listen: warm, then start.
    await second.warm()

    // Warmed from the prior snapshot with the full prior entry count...
    expect(infoLines(logger)).toContain('programmes index loaded: 3 entries (source: snapshot)')
    expect(second.getSource()).toBe('snapshot')
    expect(second.entries().size).toBe(3)
    expect(deadFetch).toHaveBeenCalledTimes(0)

    second.start()

    // ...start() hands back with the background crawl in flight, and the full
    // index is served meanwhile: no cold crawl stands between restart and serving.
    await untilTrue(() => deadFetch.mock.calls.length > 0)
    expect(second.getSource()).toBe('snapshot')
    expect(second.entries().size).toBe(3)
    expect(second.entries().has('b0two')).toBe(true)

    // The unreachable crawl fails; the snapshot copy is kept, in memory and on disk.
    for (const reject of hanging) reject(new TypeError('fetch failed: getaddrinfo ENOTFOUND www.bbc.co.uk'))
    await untilTrue(() =>
      logger.warn.mock.calls.some((c) => String(c[0]).includes('crawl yielded 0 usable entries; keeping 3 entries')),
    )
    expect(second.getSource()).toBe('snapshot')
    expect(second.entries().size).toBe(3)
    expect(readFileSync(snapshotPath, 'utf8')).toBe(snapshotBefore)
    vi.clearAllTimers()
  })

  // spec: resolver-packaging/virgin-host-reports-an-honest-empty-index-and-re-crawls-in-the-background
  it('a virgin host with the seeded-empty snapshot reports source empty and schedules a background crawl', async () => {
    // What env_rendering seeds on a fresh host: an empty file.
    writeFileSync(snapshotPath, '', 'utf8')
    const logger = makeLogger()
    const fetchImpl = vi.fn(async () => new Response(pageBody([radioRow('b0new', 'Brand New Show')]), { status: 200 }))
    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()

    const lines = infoLines(logger)
    expect(lines).toContain('programmes index loaded: 0 entries (source: empty)')
    expect(lines.some((l) => l.includes('source: snapshot'))).toBe(false)
    expect(refresher.getSource()).toBe('empty')
    expect(fetchImpl).toHaveBeenCalledTimes(0)

    refresher.start()
    await untilTrue(() => refresher.getSource() === 'network')

    expect(fetchImpl).toHaveBeenCalled()
    expect(refresher.entries().has('b0new')).toBe(true)
    vi.clearAllTimers()
  })
})
