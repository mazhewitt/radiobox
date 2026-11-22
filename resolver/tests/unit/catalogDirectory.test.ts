import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync, writeFileSync, mkdtempSync, rmSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import {
  parseDirectory,
  loadCatalog,
  type Logger,
} from '../../src/catalog/directory.js'

const FIXTURE_PATH = join(__dirname, 'fixtures', 'podcasts-directory.json')
const fixtureRaw = readFileSync(FIXTURE_PATH, 'utf8')

function noopLogger(): Logger {
  return { warn: vi.fn(), info: vi.fn() }
}

let tmpDir: string
let snapshotPath: string

beforeEach(() => {
  tmpDir = mkdtempSync(join(tmpdir(), 'catalog-directory-test-'))
  snapshotPath = join(tmpDir, 'catalog-snapshot.json')
})

afterEach(() => {
  vi.restoreAllMocks()
  rmSync(tmpDir, { recursive: true, force: true })
})

describe('parseDirectory', () => {
  // spec: podcasts/malformed-directory-entries-are-skipped-not-fatal
  it('parses all well-formed entries, skipping malformed ones', () => {
    const logger = noopLogger()
    const catalog = parseDirectory(fixtureRaw, logger)
    expect(catalog.size).toBe(17)
  })

  it('maps fields correctly for a known entry', () => {
    const logger = noopLogger()
    const catalog = parseDirectory(fixtureRaw, logger)
    const entry = catalog.get('b006qykl')
    expect(entry).toBeDefined()
    expect(entry?.programme_id).toBe('b006qykl')
    expect(entry?.title).toBe('In Our Time')
    expect(entry?.feed_url).toBe('https://podcasts.files.bbci.co.uk/b006qykl.rss')
    expect(entry?.network_id).toBe('radio4')
    expect(entry?.last_publish_date).toBe('2026-07-03T17:00:00+0100')
    expect(entry?.title_phonetic).toHaveLength(2)
    expect(typeof entry?.title_phonetic[0]).toBe('string')
    expect(typeof entry?.title_phonetic[1]).toBe('string')
  })

  // spec: podcasts/malformed-directory-entries-are-skipped-not-fatal
  it('skips the entry missing a feedUrl', () => {
    const logger = noopLogger()
    const catalog = parseDirectory(fixtureRaw, logger)
    expect(catalog.has('b0missing')).toBe(false)
  })

  it('skips the entry missing a title', () => {
    const logger = noopLogger()
    const catalog = parseDirectory(fixtureRaw, logger)
    expect(catalog.has('b0notitle')).toBe(false)
  })

  // spec: podcasts/malformed-directory-entries-are-skipped-not-fatal
  it('logs a warning with the skip count', () => {
    const logger = noopLogger()
    parseDirectory(fixtureRaw, logger)
    expect(logger.warn).toHaveBeenCalledWith(expect.stringContaining('2'))
  })

  it('includes both entries of the More or Less duplicate pair', () => {
    const logger = noopLogger()
    const catalog = parseDirectory(fixtureRaw, logger)
    const first = catalog.get('p02nrss1')
    const second = catalog.get('b006qshd')
    expect(first).toBeDefined()
    expect(second).toBeDefined()
    expect(first?.title).toBe('More or Less')
    expect(second?.title).toBe('More or Less')
    expect(first?.last_publish_date).toBe('2026-07-01T09:00:00+0100')
    expect(second?.last_publish_date).toBe('2025-09-27T06:00:00+0100')
  })
})

describe('loadCatalog — failure ladder', () => {
  it('uses the network result and writes a snapshot when the fetch succeeds', async () => {
    const logger = noopLogger()
    const fetchImpl = vi.fn().mockResolvedValue(new Response(fixtureRaw, { status: 200 }))

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath,
      fetchImpl,
    })

    expect(result.source).toBe('network')
    expect(result.catalog.size).toBe(17)
    expect(existsSync(snapshotPath)).toBe(true)
    const written = readFileSync(snapshotPath, 'utf8')
    expect(written.length).toBeGreaterThan(0)
    expect(() => JSON.parse(written)).not.toThrow()
  })

  it('falls back to the snapshot when the network fetch fails', async () => {
    writeFileSync(snapshotPath, fixtureRaw, 'utf8')
    const logger = noopLogger()
    const fetchImpl = vi.fn().mockRejectedValue(new Error('boom'))

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath,
      fetchImpl,
    })

    expect(result.source).toBe('snapshot')
    expect(result.catalog.size).toBe(17)
    // parseDirectory may add its own skip-count WARN for the fixture; only the
    // fetch-failure WARN is counted here.
    const fetchWarns = logger.warn.mock.calls.filter((c) => String(c[0]).includes('fetch failed'))
    expect(fetchWarns).toHaveLength(1)
    expect(String(fetchWarns[0][0])).toContain('falling back to snapshot')
  })

  // spec: podcasts/no-network-and-no-snapshot-degrades-to-tier-3-not-failure
  it('logs a single WARN carrying both the fetch failure and the missing snapshot', async () => {
    const logger = noopLogger()
    const fetchImpl = vi.fn().mockRejectedValue(new Error('boom'))

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath: join(tmpDir, 'does-not-exist.json'),
      fetchImpl,
    })

    expect(result.source).toBe('empty')
    expect(result.catalog.size).toBe(0)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    const msg = String(logger.warn.mock.calls[0][0])
    expect(msg).toContain('boom')
    expect(msg).toContain('no snapshot')
  })

  it('returns an empty catalog without throwing when both network and snapshot fail', async () => {
    const logger = noopLogger()
    const fetchImpl = vi.fn().mockRejectedValue(new Error('boom'))
    const missingSnapshotPath = join(tmpDir, 'does-not-exist.json')

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath: missingSnapshotPath,
      fetchImpl,
    })

    expect(result.source).toBe('empty')
    expect(result.catalog.size).toBe(0)
  })

  it('treats a present-but-EMPTY snapshot file as absent (source: empty, not a fake snapshot)', async () => {
    // The deployment seeds /var/lib/radiobox/catalog-snapshot.json as an EMPTY
    // file so podman bind-mounts a file, not a directory. A never-written seed
    // must behave exactly like a missing snapshot: JSON parse fails → empty.
    writeFileSync(snapshotPath, '', 'utf8')
    const logger = noopLogger()
    const fetchImpl = vi.fn().mockRejectedValue(new Error('boom'))

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath,
      fetchImpl,
    })

    expect(result.source).toBe('empty')
    expect(result.catalog.size).toBe(0)
    expect(logger.warn).toHaveBeenCalledTimes(1)
  })

  it('does NOT overwrite a good snapshot when the fetch yields zero usable entries (schema drift)', async () => {
    // Pre-seed a good snapshot, then simulate the BBC shipping an unexpected
    // top-level shape (no `podcasts` array): parse yields 0 entries. The good
    // snapshot must survive and be used, not be clobbered with garbage.
    writeFileSync(snapshotPath, fixtureRaw, 'utf8')
    const logger = noopLogger()
    const driftedRaw = JSON.stringify({ items: [], version: 2 })
    const fetchImpl = vi.fn().mockResolvedValue(new Response(driftedRaw, { status: 200 }))

    const result = await loadCatalog(logger, {
      url: 'http://test.invalid',
      snapshotPath,
      fetchImpl,
    })

    // Fell through to the snapshot rung, and the snapshot is intact (17 entries).
    expect(result.source).toBe('snapshot')
    expect(result.catalog.size).toBe(17)
    expect(readFileSync(snapshotPath, 'utf8')).toBe(fixtureRaw)
  })
})
