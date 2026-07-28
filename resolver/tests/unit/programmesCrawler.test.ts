import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs'
import { join } from 'node:path'
import {
  azPageUrl,
  crawlLetter,
  crawlAllLetters,
  serializeIndexSnapshot,
  parseIndexSnapshot,
  ProgrammesIndexRefresher,
} from '../../src/catalog/programmesCrawler.js'
import { buildProgrammesIndex, type ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'
import { phoneticEncode } from '../../src/catalog/directory.js'

const BASE = 'http://az.test.invalid/programmes'
const NOW = '2026-01-01T00:00:00Z'

let tmpDir: string
let snapshotPath: string

function makeLogger() {
  return { warn: vi.fn(), info: vi.fn() }
}

/** One radio brand/series row, shaped like the real `tleo_titles[]` entry. */
function radioRow(pid: string, title: string, type: 'brand' | 'series' = 'brand', fbd = '2020-01-01T00:00:00Z') {
  return {
    // The OUTER title is the inverted A–Z display string; the builder must never read it.
    title: `${title}, Inverted`,
    programme: {
      pid,
      title,
      type,
      ownership: { service: { id: 'bbc_radio_four', type: 'radio' } },
      first_broadcast_date: fbd,
    },
  }
}

/** A television row — filtered out by the builder, so it yields 0 usable entries. */
function tvRow(pid: string) {
  return {
    title: `TV ${pid}`,
    programme: {
      pid,
      title: `TV ${pid}`,
      type: 'brand',
      ownership: { service: { id: 'bbc_one', type: 'tv' } },
      first_broadcast_date: '2020-01-01T00:00:00Z',
    },
  }
}

function pageBody(page: number, total: number, offset: number, rows: unknown[]): string {
  return JSON.stringify({ atoz: { page, limit: 30, total, offset, tleo_titles: rows } })
}

function rows(n: number, prefix: string) {
  return Array.from({ length: n }, (_, i) => radioRow(`${prefix}${i}`, `${prefix} Show ${i}`))
}

function ok(body: string) {
  return new Response(body, { status: 200 })
}

function notFound() {
  return new Response('<html>404</html>', { status: 404 })
}

beforeEach(() => {
  tmpDir = mkdtempSync('/tmp/programmes-crawler-test-')
  snapshotPath = join(tmpDir, 'programmes-index-snapshot.json')
  vi.useFakeTimers()
  vi.setSystemTime(new Date(NOW))
})

afterEach(() => {
  vi.setSystemTime(new Date(NOW))
  vi.restoreAllMocks()
  vi.useRealTimers()
  rmSync(tmpDir, { recursive: true, force: true })
})

describe('azPageUrl', () => {
  it('percent-encodes the letter and carries the page number', () => {
    expect(azPageUrl(BASE, 'p', 1)).toBe(`${BASE}/a-z/by/p/player.json?page=1`)
    expect(azPageUrl(BASE, '@', 3)).toBe(`${BASE}/a-z/by/%40/player.json?page=3`)
  })
})

describe('crawlLetter', () => {
  it('stops once offset + returned >= total', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 45, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(ok(pageBody(2, 45, 30, rows(15, 'b'))))

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(pages).toHaveLength(2)
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('treats a 404 on page 2 as a clean end of letter, keeping page 1 and not warning', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 500, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(notFound())

    const pages = await crawlLetter('z', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(pages).toHaveLength(1)
    expect(pages[0].tleo_titles).toHaveLength(30)
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('warns and yields no pages on a 404 for page 1', async () => {
    const logger = makeLogger()
    const fetchImpl = vi.fn().mockResolvedValueOnce(notFound())

    const pages = await crawlLetter('q', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(pages).toHaveLength(0)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/404/)
  })

  it('warns and stops the letter on any other non-2xx', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 500, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(new Response('boom', { status: 503 }))

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(pages).toHaveLength(1)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/503/)
  })

  it('keeps paginating when total is 0 on a non-empty page, and warns about it', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      // total 0 but 3 rows — a bare `offset + n >= total` would stop here and
      // silently truncate the letter.
      .mockResolvedValueOnce(ok(pageBody(1, 0, 0, rows(3, 'a'))))
      .mockResolvedValueOnce(ok(pageBody(2, 0, 30, rows(2, 'b'))))
      .mockResolvedValueOnce(notFound())

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(fetchImpl).toHaveBeenCalledTimes(3)
    expect(pages).toHaveLength(2)
    // Exactly one truncation-hazard warn for the letter, and none for the 404.
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/total 0/i)
  })

  it('stops on an empty page without warning', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 500, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(ok(pageBody(2, 500, 30, [])))

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(pages).toHaveLength(2)
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('warns and stops the letter on an unparseable page body, keeping earlier pages', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 500, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(ok('<html>not json</html>'))

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(pages).toHaveLength(1)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/unparseable/i)
  })

  it('fires the maxPages backstop and warns', async () => {
    const logger = makeLogger()
    const fetchImpl = vi.fn(async () => ok(pageBody(1, 100_000, 0, rows(30, 'a'))))

    const pages = await crawlLetter('a', logger, { fetchImpl, delayMs: 0, maxPages: 2, baseUrl: BASE })

    expect(fetchImpl).toHaveBeenCalledTimes(2)
    expect(pages).toHaveLength(2)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    const warning = String(logger.warn.mock.calls[0][0])
    expect(warning).toMatch(/truncat/i)
    // Actionable: the rows collected and the reported total, so a recurrence is
    // diagnosable from the one log line instead of a 3.5-minute re-crawl.
    expect(warning).toContain('60 of a reported 100000 rows')
  })

  // Regression, first full 27-letter crawl (2026-07-28): the shipped cap was 40
  // pages, fitted to letter `c` (874 rows → 30 pages). Letters `s` and `t` both
  // exceed 1,200 rows, so the backstop fired on real data and silently dropped
  // the tail of the two biggest letters — taking `Today`, `The World at One`
  // and `The News Quiz` with it. This drives the SHIPPED default (no `maxPages`
  // override) through a letter larger than any real one.
  it('the shipped page cap does not truncate a letter far larger than any real one', async () => {
    const logger = makeLogger()
    const TOTAL = 1_800 // 60 pages — 50% above the largest real letter
    const fetchImpl = vi.fn(async (url: string) => {
      const page = Number(new URL(url).searchParams.get('page'))
      const offset = (page - 1) * 30
      if (offset >= TOTAL) return ok(pageBody(page, TOTAL, offset, []))
      return ok(pageBody(page, TOTAL, offset, rows(30, `p${page}`)))
    })

    const pages = await crawlLetter('s', logger, { fetchImpl, delayMs: 0, baseUrl: BASE })

    expect(pages).toHaveLength(TOTAL / 30)
    expect(pages.reduce((n, p) => n + p.tleo_titles.length, 0)).toBe(TOTAL)
    // Terminated on `offset + returned >= total`, not on the backstop.
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('spaces requests by the production default delay when delayMs is not overridden', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 45, 0, rows(30, 'a'))))
      .mockResolvedValueOnce(ok(pageBody(2, 45, 30, rows(15, 'b'))))

    // No delayMs override — this is the only test that exercises the shipped
    // 200 ms spacing, so that "politely spaced" cannot silently become 0.
    const promise = crawlLetter('a', logger, { fetchImpl, baseUrl: BASE })

    await vi.advanceTimersByTimeAsync(0)
    expect(fetchImpl).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(199)
    expect(fetchImpl).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(1)
    expect(fetchImpl).toHaveBeenCalledTimes(2)

    await promise
  })

  it('aborts a request that exceeds timeoutMs', async () => {
    const logger = makeLogger()
    let captured: AbortSignal | undefined
    const fetchImpl = vi.fn((_url: string, init: RequestInit) => {
      captured = init.signal as AbortSignal
      return new Promise<Response>((_resolve, reject) => {
        init.signal?.addEventListener('abort', () => reject(new Error('aborted')))
      })
    })

    const promise = crawlLetter('a', logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      delayMs: 0,
      timeoutMs: 5_000,
      baseUrl: BASE,
    })
    const settled = expect(promise).rejects.toThrow()

    await vi.advanceTimersByTimeAsync(5_000)
    await settled

    expect(captured?.aborted).toBe(true)
  })
})

describe('crawlAllLetters', () => {
  it('crawls 27 letters sequentially, including a percent-encoded @', async () => {
    const logger = makeLogger()
    const seen: string[] = []
    let inFlight = 0
    let maxInFlight = 0
    const fetchImpl = vi.fn(async (url: string) => {
      seen.push(url)
      inFlight++
      maxInFlight = Math.max(maxInFlight, inFlight)
      await Promise.resolve()
      inFlight--
      return ok(pageBody(1, 1, 0, rows(1, 'x')))
    })

    const pages = await crawlAllLetters(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      delayMs: 0,
      baseUrl: BASE,
    })

    expect(fetchImpl).toHaveBeenCalledTimes(27)
    expect(pages).toHaveLength(27)
    expect(maxInFlight).toBe(1)
    expect(seen[0]).toBe(azPageUrl(BASE, 'a', 1))
    expect(seen[25]).toBe(azPageUrl(BASE, 'z', 1))
    expect(seen[26]).toBe(`${BASE}/a-z/by/%40/player.json?page=1`)
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('warns and skips a letter whose fetch throws, still crawling the rest', async () => {
    const logger = makeLogger()
    const fetchImpl = vi.fn(async (url: string) => {
      if (url.includes('/by/c/')) throw new Error('socket hang up')
      return ok(pageBody(1, 1, 0, rows(1, 'x')))
    })

    const pages = await crawlAllLetters(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      delayMs: 0,
      baseUrl: BASE,
      letters: ['a', 'b', 'c', 'd'],
    })

    expect(pages).toHaveLength(3)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/socket hang up/)
  })
})

describe('snapshot serialize/parse', () => {
  function sampleIndex() {
    const logger = makeLogger()
    return buildProgrammesIndex(
      [
        {
          page: 1,
          limit: 30,
          total: 2,
          offset: 0,
          tleo_titles: [radioRow('b001', 'The Archers'), radioRow('b002', 'Front Row', 'series')],
        },
      ],
      logger,
    )
  }

  it('round-trips an index', () => {
    const logger = makeLogger()
    const index = sampleIndex()
    const parsed = parseIndexSnapshot(serializeIndexSnapshot(index), logger)

    expect(parsed).not.toBeNull()
    expect([...parsed!.entries()]).toEqual([...index.entries()])
    expect(logger.warn).not.toHaveBeenCalled()
  })

  it('returns null for malformed JSON, a bad version, or a missing entries array', () => {
    const logger = makeLogger()
    expect(parseIndexSnapshot('not json', logger)).toBeNull()
    expect(parseIndexSnapshot(JSON.stringify({ version: 2, entries: [] }), logger)).toBeNull()
    expect(parseIndexSnapshot(JSON.stringify({ version: 1 }), logger)).toBeNull()
    expect(parseIndexSnapshot(JSON.stringify({ version: 1, entries: {} }), logger)).toBeNull()
  })

  it('recomputes a bad title_phonetic rather than dropping the row', () => {
    const logger = makeLogger()
    const raw = JSON.stringify({
      version: 1,
      built_at: NOW,
      entries: [
        {
          programme_id: 'b001',
          title: 'The Archers',
          kind: 'brand',
          network_id: 'bbc_radio_four',
          first_broadcast_date: '',
          title_phonetic: 'nonsense',
        },
      ],
    })

    const parsed = parseIndexSnapshot(raw, logger)
    expect(parsed!.get('b001')!.title_phonetic).toEqual(phoneticEncode('The Archers'))
  })

  it('skips rows missing a title, a pid, or with a bad kind, and counts them in one warn', () => {
    const logger = makeLogger()
    const raw = JSON.stringify({
      version: 1,
      built_at: NOW,
      entries: [
        { programme_id: 'b001', title: '', kind: 'brand', network_id: '', first_broadcast_date: '', title_phonetic: ['', ''] },
        { programme_id: '', title: 'No PID', kind: 'brand', network_id: '', first_broadcast_date: '', title_phonetic: ['', ''] },
        { programme_id: 'b003', title: 'Bad Kind', kind: 'episode', network_id: '', first_broadcast_date: '', title_phonetic: ['', ''] },
        { programme_id: 'b004', title: 'Good One', kind: 'series', network_id: '', first_broadcast_date: '', title_phonetic: ['', ''] },
      ],
    })

    const parsed = parseIndexSnapshot(raw, logger)
    expect(parsed!.size).toBe(1)
    expect(parsed!.has('b004')).toBe(true)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(String(logger.warn.mock.calls[0][0])).toMatch(/3/)
  })
})

describe('ProgrammesIndexRefresher', () => {
  function goodSnapshot(): string {
    const entries: ProgrammesIndexEntry[] = [
      {
        programme_id: 'b0old',
        title: 'Old Show',
        kind: 'brand',
        network_id: 'bbc_radio_four',
        first_broadcast_date: '',
        title_phonetic: phoneticEncode('Old Show'),
      },
    ]
    return JSON.stringify({ version: 1, built_at: NOW, entries })
  }

  it('warm() reads the snapshot and never touches the network', async () => {
    const logger = makeLogger()
    writeFileSync(snapshotPath, goodSnapshot(), 'utf8')
    const fetchImpl = vi.fn()

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
    })

    await refresher.warm()

    expect(fetchImpl).toHaveBeenCalledTimes(0)
    expect(refresher.entries().size).toBe(1)
    expect(refresher.getSource()).toBe('snapshot')
  })

  it('warm() with no snapshot yields an empty index and does not throw', async () => {
    const logger = makeLogger()
    const fetchImpl = vi.fn()

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
    })

    await refresher.warm()

    expect(refresher.entries().size).toBe(0)
    expect(refresher.getSource()).toBe('empty')
    expect(fetchImpl).toHaveBeenCalledTimes(0)
    expect(logger.warn).toHaveBeenCalledTimes(1)
  })

  it('start() runs the crawl in the background and logs completion', async () => {
    const logger = makeLogger()
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(ok(pageBody(1, 1, 0, [radioRow('b0new', 'Brand New Show')])))

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()
    expect(refresher.entries().size).toBe(0)

    refresher.start()
    await vi.advanceTimersByTimeAsync(10)

    expect(refresher.entries().size).toBe(1)
    expect(refresher.getSource()).toBe('network')
    expect(refresher.entries().has('b0new')).toBe(true)
    expect(logger.info.mock.calls.some((c) => /background crawl/i.test(String(c[0])))).toBe(true)
    // The snapshot was persisted for the next start.
    expect(JSON.parse(readFileSync(snapshotPath, 'utf8')).entries).toHaveLength(1)
  })

  it('a crawl yielding zero usable entries keeps prior entries, source, and the snapshot byte-identical', async () => {
    const logger = makeLogger()
    writeFileSync(snapshotPath, goodSnapshot(), 'utf8')
    const before = readFileSync(snapshotPath, 'utf8')

    // Only television rows survive the fetch — the builder yields 0 entries.
    // A FRESH Response per call: a body can only be read once, so a shared
    // mockResolvedValue would make the second crawl fail for the wrong reason.
    const fetchImpl = vi.fn(async () => ok(pageBody(1, 1, 0, [tvRow('b0tv')])))

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()
    expect(refresher.entries().size).toBe(1)
    expect(refresher.getSource()).toBe('snapshot')

    await (refresher as any).refresh()

    expect(refresher.entries().size).toBe(1)
    expect(refresher.entries().has('b0old')).toBe(true)
    expect(refresher.getSource()).toBe('snapshot')
    expect(readFileSync(snapshotPath, 'utf8')).toBe(before)
    expect(logger.warn).toHaveBeenCalled()
  })

  it('tick() is a no-op inside the 24h window and refreshes past it', async () => {
    const logger = makeLogger()
    writeFileSync(snapshotPath, goodSnapshot(), 'utf8')
    // A FRESH Response per call — a body can only be read once.
    const fetchImpl = vi.fn(async () => ok(pageBody(1, 1, 0, [radioRow('b0new', 'Brand New Show')])))

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()

    // warm() leaves lastFetchAt at 0, so the first tick is eligible immediately.
    await (refresher as any).tick()
    expect(fetchImpl).toHaveBeenCalledTimes(1)
    expect(refresher.getSource()).toBe('network')

    // A second tick an hour later is inside the 24h window.
    vi.setSystemTime(new Date(Date.now() + 60 * 60 * 1000))
    await (refresher as any).tick()
    expect(fetchImpl).toHaveBeenCalledTimes(1)

    // Past 24h it refreshes again.
    vi.setSystemTime(new Date(Date.now() + 25 * 60 * 60 * 1000))
    await (refresher as any).tick()
    expect(fetchImpl).toHaveBeenCalledTimes(2)
  })

  it('backs off exponentially while the crawl keeps yielding zero usable entries', async () => {
    const logger = makeLogger()
    const at: number[] = []
    // Every crawl completes but yields nothing usable (schema drift / a block):
    // the soft-failure branch, which is the path that would otherwise re-crawl
    // back-to-back for ever.
    const fetchImpl = vi.fn(async () => {
      at.push(Date.now())
      return ok(pageBody(1, 1, 0, [tvRow('b0tv')]))
    })

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()
    refresher.start()

    const THREE_HOURS = 3 * 60 * 60 * 1000
    await vi.advanceTimersByTimeAsync(THREE_HOURS)

    // A flat 60 s retry would be ~180 crawls in three hours. Backoff
    // (5 → 10 → 20 → 40 → 60 → 60 min) keeps it in single figures.
    expect(at.length).toBeGreaterThanOrEqual(3)
    expect(at.length).toBeLessThanOrEqual(8)

    const gaps = at.slice(1).map((t, i) => t - at[i])
    // Strictly growing until the ceiling, and never above it.
    expect(gaps[0]).toBeGreaterThanOrEqual(5 * 60 * 1000)
    expect(gaps[1]).toBeGreaterThan(gaps[0])
    expect(gaps[2]).toBeGreaterThan(gaps[1])
    for (const g of gaps) expect(g).toBeLessThanOrEqual(60 * 60 * 1000)

    // Still degraded throughout: nothing was replaced or persisted.
    expect(refresher.getSource()).toBe('empty')
    expect(refresher.entries().size).toBe(0)
  })

  it('recovers to the hourly cadence after the background crawl succeeds', async () => {
    const logger = makeLogger()
    // A FRESH Response per call — a body can only be read once.
    const fetchImpl = vi.fn(async () => ok(pageBody(1, 1, 0, [radioRow('b0new', 'Brand New Show')])))

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()
    refresher.start()
    await vi.advanceTimersByTimeAsync(10)
    expect(fetchImpl).toHaveBeenCalledTimes(1)
    expect(refresher.getSource()).toBe('network')

    // The first tick was armed at the degraded delay BEFORE the crawl resolved.
    // It fires, finds the copy fresh, and is a no-op.
    await vi.advanceTimersByTimeAsync(6 * 60 * 1000)
    expect(fetchImpl).toHaveBeenCalledTimes(1)

    // Its re-arm read the settled state, so the next 23 h are hourly no-ops.
    await vi.advanceTimersByTimeAsync(23 * 60 * 60 * 1000)
    expect(fetchImpl).toHaveBeenCalledTimes(1)

    // Past the 24 h max-age the next hourly tick re-crawls exactly once.
    await vi.advanceTimersByTimeAsync(2 * 60 * 60 * 1000)
    expect(fetchImpl).toHaveBeenCalledTimes(2)
  })

  it('replaces entries in place so a captured reference stays live across a refresh', async () => {
    const logger = makeLogger()
    writeFileSync(snapshotPath, goodSnapshot(), 'utf8')
    // A FRESH Response per call — a body can only be read once.
    const fetchImpl = vi.fn(async () => ok(pageBody(1, 1, 0, [radioRow('b0new', 'Brand New Show')])))

    const refresher = new ProgrammesIndexRefresher(logger, {
      fetchImpl: fetchImpl as unknown as typeof fetch,
      snapshotPath,
      baseUrl: BASE,
      delayMs: 0,
      letters: ['a'],
    })

    await refresher.warm()
    const liveRef = refresher.entries()
    expect(liveRef.has('b0old')).toBe(true)

    await (refresher as any).refresh()

    expect(liveRef).toBe(refresher.entries())
    expect(liveRef.size).toBe(1)
    expect(liveRef.has('b0new')).toBe(true)
    expect(liveRef.has('b0old')).toBe(false)
  })
})
