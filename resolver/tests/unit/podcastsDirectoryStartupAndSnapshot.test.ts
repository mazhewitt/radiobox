import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync, writeFileSync, mkdtempSync, rmSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import { CatalogRefresher } from '../../src/catalog/refresher.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'
import { setCatalogCache, setProgrammesIndex, hasCatalogEntry } from '../../src/mergedSearch.js'
import { ProgrammesIndexRefresher, serializeIndexSnapshot } from '../../src/catalog/programmesCrawler.js'

// The podcast directory's startup load, snapshot persistence and its isolation
// from the /programmes A–Z index (podcasts spec, "Catalog from the BBC podcast
// directory").

const fixtureRaw = readFileSync(join(__dirname, 'fixtures', 'podcasts-directory.json'), 'utf8')
const FIXTURE_COUNT = 17
const INDEX_SRC = join(__dirname, '..', '..', 'src', 'index.ts')

let tmpDir: string
let snapshotPath: string

beforeEach(() => {
  tmpDir = mkdtempSync('/tmp/podcasts-directory-startup-test-')
  snapshotPath = join(tmpDir, 'catalog-snapshot.json')
})

afterEach(() => {
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
  rmSync(tmpDir, { recursive: true, force: true })
})

function logger() {
  return { warn: vi.fn(), info: vi.fn() }
}

function okFetch(body: string) {
  return vi.fn().mockResolvedValue(new Response(body, { status: 200 }))
}

function failingFetch() {
  return vi.fn().mockRejectedValue(new Error('getaddrinfo ENOTFOUND www.bbc.co.uk'))
}

/** Position of `needle` in the resolver's startup source, asserting it is present. */
function startupPosition(source: string, needle: string): number {
  const at = source.indexOf(needle)
  expect(at, `index.ts start() should contain ${needle}`).toBeGreaterThanOrEqual(0)
  return at
}

function startupOrder(): { warm: number; populate: number; listen: number } {
  const source = readFileSync(INDEX_SRC, 'utf8')
  const start = source.indexOf('async function start()')
  expect(start).toBeGreaterThanOrEqual(0)
  const body = source.slice(start)
  return {
    warm: startupPosition(body, 'await refresher.warm()'),
    populate: startupPosition(body, 'setCatalogCache(refresher.entries())'),
    listen: startupPosition(body, 'await app.listen('),
  }
}

describe('podcast directory startup load', () => {
  // spec: podcasts/directory-is-loaded-at-startup-before-the-listener-binds
  it('fetches the directory with a bounded timeout, populates the catalog before the listener binds, and logs count and source', async () => {
    // start() awaits the directory load and installs the catalog before it binds.
    const order = startupOrder()
    expect(order.warm).toBeLessThan(order.populate)
    expect(order.populate).toBeLessThan(order.listen)

    const log = logger()
    const fetchImpl = okFetch(fixtureRaw)
    const refresher = new CatalogRefresher(log, { fetchImpl, snapshotPath, url: 'http://test.invalid/podcasts.json' })
    await refresher.warm()

    expect(fetchImpl).toHaveBeenCalledTimes(1)
    expect(fetchImpl.mock.calls[0][0]).toBe('http://test.invalid/podcasts.json')
    // Bounded: the fetch carries an abort signal.
    expect(fetchImpl.mock.calls[0][1]?.signal).toBeInstanceOf(AbortSignal)
    expect(refresher.entries().size).toBe(FIXTURE_COUNT)
    expect(refresher.getSource()).toBe('network')
    expect(log.info).toHaveBeenCalledWith(`catalog loaded: ${FIXTURE_COUNT} entries (source: network)`)

    // Bounded: a directory that never answers is abandoned at the timeout, so
    // startup still reaches the listener.
    const hanging = vi.fn((_url: string, init?: RequestInit) => new Promise<Response>((_resolve, reject) => {
      init?.signal?.addEventListener('abort', () => reject(new Error('aborted')))
    }))
    const hungLog = logger()
    const hung = new CatalogRefresher(hungLog, {
      fetchImpl: hanging as unknown as typeof fetch,
      snapshotPath: join(tmpDir, 'absent-snapshot.json'),
      timeoutMs: 20,
      url: 'http://test.invalid',
    })
    await hung.warm()
    expect(hung.getSource()).toBe('empty')
    expect(hungLog.info).toHaveBeenCalledWith('catalog loaded: 0 entries (source: empty)')
  })

  // spec: podcasts/startup-fetch-failure-falls-back-to-the-snapshot
  it('falls back to a persisted snapshot when the startup fetch fails, and startup carries on to bind', async () => {
    writeFileSync(snapshotPath, fixtureRaw, 'utf8')
    const log = logger()
    const refresher = new CatalogRefresher(log, { fetchImpl: failingFetch(), snapshotPath, url: 'http://test.invalid' })

    // warm() resolving (not rejecting) is what lets start() reach app.listen.
    await expect(refresher.warm()).resolves.toBeUndefined()

    expect(refresher.getSource()).toBe('snapshot')
    expect(refresher.entries().size).toBe(FIXTURE_COUNT)
    expect(refresher.entries().get('b006qykl')?.title).toBe('In Our Time')
    expect(log.info).toHaveBeenCalledWith(`catalog loaded: ${FIXTURE_COUNT} entries (source: snapshot)`)

    const order = startupOrder()
    expect(order.warm).toBeLessThan(order.listen)
  })
})

describe('podcast directory snapshot persistence', () => {
  // spec: podcasts/successful-fetch-persists-a-snapshot
  it('writes the raw directory JSON byte-for-byte to the snapshot path, and a write failure only warns', async () => {
    // Re-indented so a re-serialisation would be visible.
    const raw = `\n  ${JSON.stringify(JSON.parse(fixtureRaw), null, 3)}  \n`

    const refresher = new CatalogRefresher(logger(), { fetchImpl: okFetch(raw), snapshotPath, url: 'http://test.invalid' })
    await refresher.warm()
    expect(readFileSync(snapshotPath, 'utf8')).toBe(raw)

    const unwritable = join(tmpDir, 'no-such-dir', 'catalog-snapshot.json')
    const log = logger()
    const failing = new CatalogRefresher(log, { fetchImpl: okFetch(raw), snapshotPath: unwritable, url: 'http://test.invalid' })
    await failing.warm()

    expect(existsSync(unwritable)).toBe(false)
    expect(log.warn).toHaveBeenCalledWith(expect.stringContaining('catalog snapshot write failed'))
    expect(failing.getSource()).toBe('network')
    expect(failing.entries().size).toBe(FIXTURE_COUNT)
  })
})

const AZ_BASE = 'http://az.test.invalid/programmes'

/** One radio brand row of an A–Z player-slice page, shaped like `tleo_titles[]`. */
function azRow(pid: string, title: string) {
  return {
    title,
    programme: {
      pid,
      title,
      type: 'brand',
      ownership: { service: { id: 'bbc_radio_four', type: 'radio' } },
      first_broadcast_date: '2020-01-01T00:00:00Z',
    },
  }
}

function azPage(rows: unknown[]): string {
  return JSON.stringify({ atoz: { page: 1, limit: 30, total: rows.length, offset: 0, tleo_titles: rows } })
}

function indexSnapshot(pid: string, title: string): string {
  const entry: ProgrammesIndexEntry = {
    programme_id: pid,
    title,
    kind: 'brand',
    network_id: 'bbc_radio_four',
    first_broadcast_date: '',
    title_phonetic: phoneticEncode(title),
  }
  return serializeIndexSnapshot(new Map([[pid, entry]]))
}

describe('A–Z index isolation from the directory catalog', () => {
  // spec: podcasts/the-a-z-index-does-not-enter-the-directory-catalog
  it('building and refreshing the A–Z index adds nothing to the directory catalog', async () => {
    const directory = new CatalogRefresher(logger(), { fetchImpl: okFetch(fixtureRaw), snapshotPath, url: 'http://test.invalid' })
    await directory.warm()
    setCatalogCache(directory.entries())
    const catalogPids = [...directory.entries().keys()].sort()
    expect(catalogPids).toHaveLength(FIXTURE_COUNT)

    // Build: the startup load from the index snapshot, installed as start() does.
    const indexSnapshotPath = join(tmpDir, 'programmes-index-snapshot.json')
    writeFileSync(indexSnapshotPath, indexSnapshot('b0000az1', 'Gardeners Question Time Extra'), 'utf8')
    // A fresh Response per call: a body can only be read once.
    const azFetch = vi.fn(async () => new Response(azPage([
      azRow('p0000az2', 'The Archers Omnibus Special'),
      azRow('m0000az3', 'In Our Time Revisited'),
    ]), { status: 200 }))
    const index = new ProgrammesIndexRefresher(logger(), {
      fetchImpl: azFetch as unknown as typeof fetch,
      snapshotPath: indexSnapshotPath,
      baseUrl: AZ_BASE,
      delayMs: 0,
      letters: ['a'],
    })
    await index.warm()
    setProgrammesIndex(index.entries())
    expect(index.getSource()).toBe('snapshot')
    expect([...index.entries().keys()]).toEqual(['b0000az1'])

    expect(hasCatalogEntry('b0000az1')).toBe(false)
    expect(directory.entries().size).toBe(FIXTURE_COUNT)
    expect([...directory.entries().keys()].sort()).toEqual(catalogPids)

    // Refresh: the crawl replaces the live index map in place.
    await (index as unknown as { refresh(): Promise<void> }).refresh()
    expect(azFetch).toHaveBeenCalledTimes(1)
    expect(index.getSource()).toBe('network')
    expect([...index.entries().keys()].sort()).toEqual(['m0000az3', 'p0000az2'])

    for (const pid of ['b0000az1', 'p0000az2', 'm0000az3']) {
      expect(hasCatalogEntry(pid), pid).toBe(false)
    }
    expect(directory.entries().size).toBe(FIXTURE_COUNT)
    expect([...directory.entries().keys()].sort()).toEqual(catalogPids)
    expect(hasCatalogEntry('b006qykl')).toBe(true)
  })
})
