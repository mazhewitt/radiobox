import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { writeFileSync, mkdtempSync, rmSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import { CatalogRefresher } from '../../src/catalog/refresher.js'

const VALID_RSS = (pid: string, title: string, episodeTitle: string) => `<?xml version="1.0"?>
<rss version="2.0">
  <channel>
    <title>${title}</title>
    <item>
      <title>${episodeTitle}</title>
      <enclosure url="https://example.com/${pid}/m001abcd/episode.mp3" type="audio/mpeg" />
    </item>
  </channel>
</rss>`

let tmpDir: string
let yamlPath: string

function makeYaml(pids: string[]): void {
  const content = `podcasts:\n${pids.map(p => `  - ${p}`).join('\n')}\n`
  writeFileSync(yamlPath, content, 'utf8')
}

const noopLogger = { warn: vi.fn(), info: vi.fn() }

beforeEach(() => {
  tmpDir = mkdtempSync(join(tmpdir(), 'catalog-test-'))
  yamlPath = join(tmpDir, 'podcasts.yaml')
  vi.clearAllMocks()
})

afterEach(() => {
  vi.restoreAllMocks()
  rmSync(tmpDir, { recursive: true })
})

describe('CatalogRefresher — YAML validation', () => {
  it('throws on a malformed PID at construction', () => {
    makeYaml(['b006qykl', 'notvalid'])
    expect(() => new CatalogRefresher(yamlPath, noopLogger)).toThrow(/invalid programme ID "notvalid"/)
  })

  it('throws on a PID that is too short', () => {
    makeYaml(['b006qyk'])
    expect(() => new CatalogRefresher(yamlPath, noopLogger)).toThrow(/invalid programme ID/)
  })

  it('accepts four valid PIDs without throwing', () => {
    makeYaml(['b006qykl', 'b006qnmr', 'b006qpgr', 'b006qnx3'])
    expect(() => new CatalogRefresher(yamlPath, noopLogger)).not.toThrow()
  })
})

describe('CatalogRefresher — warm()', () => {
  it('populates the cache on successful fetch', async () => {
    makeYaml(['b006qykl'])
    vi.spyOn(global, 'fetch').mockResolvedValueOnce(
      new Response(VALID_RSS('b006qykl', 'In Our Time', 'Ep 1'), { status: 200 }),
    )
    const refresher = new CatalogRefresher(yamlPath, noopLogger)
    await refresher.warm()

    const entries = refresher.entries()
    expect(entries.size).toBe(1)
    expect(entries.get('b006qykl')).toMatchObject({
      programme_id: 'b006qykl',
      brand_title: 'In Our Time',
      latest_episode_title: 'Ep 1',
    })
  })

  it('omits an entry from the cache when the first warm fails', async () => {
    makeYaml(['b006qykl', 'b006qnmr'])
    vi.spyOn(global, 'fetch')
      .mockResolvedValueOnce(new Response(VALID_RSS('b006qykl', 'In Our Time', 'Ep 1'), { status: 200 }))
      .mockResolvedValueOnce(new Response('', { status: 404 }))

    const refresher = new CatalogRefresher(yamlPath, noopLogger)
    await refresher.warm()

    const entries = refresher.entries()
    expect(entries.size).toBe(1)
    expect(entries.has('b006qykl')).toBe(true)
    expect(entries.has('b006qnmr')).toBe(false)
    expect(noopLogger.warn).toHaveBeenCalledWith(expect.stringContaining('b006qnmr'))
  })

  it('logs cached count and yaml count after warm', async () => {
    makeYaml(['b006qykl'])
    vi.spyOn(global, 'fetch').mockResolvedValueOnce(
      new Response(VALID_RSS('b006qykl', 'In Our Time', 'Ep 1'), { status: 200 }),
    )
    const refresher = new CatalogRefresher(yamlPath, noopLogger)
    await refresher.warm()
    expect(noopLogger.info).toHaveBeenCalledWith(expect.stringContaining('1/1'))
  })
})

describe('CatalogRefresher — periodic refresh', () => {
  it('keeps the prior cached value when a refresh tick fails for an entry', async () => {
    makeYaml(['b006qykl'])
    const fetchSpy = vi.spyOn(global, 'fetch')
      // First warm succeeds
      .mockResolvedValueOnce(new Response(VALID_RSS('b006qykl', 'In Our Time', 'Ep 1'), { status: 200 }))
      // Refresh tick fails
      .mockResolvedValueOnce(new Response('', { status: 503 }))

    const refresher = new CatalogRefresher(yamlPath, noopLogger)
    await refresher.warm()
    expect(refresher.entries().get('b006qykl')?.brand_title).toBe('In Our Time')

    // Manually call the private refresh method via cast
    await (refresher as any).refresh()

    expect(refresher.entries().get('b006qykl')?.brand_title).toBe('In Our Time')
    expect(noopLogger.warn).toHaveBeenCalledWith(expect.stringContaining('b006qykl'))
  })
})
