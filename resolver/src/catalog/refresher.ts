import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import yaml from 'js-yaml'
import { XMLParser } from 'fast-xml-parser'

const RSS_BASE_URL = (process.env.RADIOBOX_RSS_BASE_URL ?? 'https://podcasts.files.bbci.co.uk').replace(/\/$/, '')
const RSS_FETCH_TIMEOUT_MS = 10_000
const REFRESH_INTERVAL_MS = 60 * 60 * 1_000 // 1 hour

const PID_RE = /^b[0-9a-z]{7}$/

export interface CatalogEntry {
  programme_id: string
  brand_title: string
  latest_episode_vpid: string | null
  latest_episode_title: string | null
  fetched_at: string
}

const xmlParser = new XMLParser({
  ignoreAttributes: false,
  attributeNamePrefix: '@_',
  parseTagValue: true,
  trimValues: true,
})

function toArray<T>(value: T | T[] | undefined): T[] {
  if (!value) return []
  return Array.isArray(value) ? value : [value]
}

function loadPidsFromYaml(yamlPath: string): string[] {
  const raw = readFileSync(yamlPath, 'utf8')
  const doc = yaml.load(raw) as { podcasts?: unknown }

  if (!doc || typeof doc !== 'object' || !Array.isArray(doc.podcasts)) {
    throw new Error(`podcasts.yaml must have a top-level "podcasts" array`)
  }

  const pids: string[] = []
  for (const entry of doc.podcasts) {
    if (typeof entry !== 'string' || !PID_RE.test(entry)) {
      throw new Error(`podcasts.yaml: invalid programme ID "${entry}" — must match ^b[0-9a-z]{7}$`)
    }
    pids.push(entry)
  }
  return pids
}

async function fetchEntry(pid: string): Promise<CatalogEntry> {
  const ac = new AbortController()
  const timer = setTimeout(() => ac.abort(), RSS_FETCH_TIMEOUT_MS)
  let response: Response
  try {
    response = await fetch(`${RSS_BASE_URL}/${pid}.rss`, { signal: ac.signal })
  } finally {
    clearTimeout(timer)
  }

  if (!response.ok) {
    throw new Error(`RSS feed returned HTTP ${response.status} for ${pid}`)
  }

  const xml = await response.text()
  let parsed: any
  try {
    parsed = xmlParser.parse(xml)
  } catch (err) {
    throw new Error(`Failed to parse RSS for ${pid}: ${err instanceof Error ? err.message : String(err)}`)
  }

  const channel = parsed?.rss?.channel
  const brandTitle = typeof channel?.title === 'string' ? channel.title.trim() : null
  if (!brandTitle) {
    throw new Error(`RSS feed for ${pid} has no <title>`)
  }

  const items = toArray(channel?.item)
  const latest = items[0]
  const latestEpisodeTitle = latest && typeof latest.title === 'string' ? latest.title.trim() : null

  // VPID is advisory — tier1Rss.ts always plays items[0] regardless.
  // We extract it for observability only.
  const enclosureUrl: string | null = latest?.enclosure?.['@_url'] ?? null
  const vpidMatch = enclosureUrl ? /\/([mp][0-9a-z]{7})\//.exec(enclosureUrl) : null
  const latestEpisodeVpid = vpidMatch ? vpidMatch[1] : null

  return {
    programme_id: pid,
    brand_title: brandTitle,
    latest_episode_vpid: latestEpisodeVpid,
    latest_episode_title: latestEpisodeTitle,
    fetched_at: new Date().toISOString(),
  }
}

export class CatalogRefresher {
  private readonly pids: string[]
  private readonly cache = new Map<string, CatalogEntry>()
  private readonly logger: { warn: (msg: string) => void; info: (msg: string) => void }

  constructor(
    yamlPath: string,
    logger: { warn: (msg: string) => void; info: (msg: string) => void } = console,
  ) {
    this.pids = loadPidsFromYaml(yamlPath)
    this.logger = logger
  }

  entries(): ReadonlyMap<string, CatalogEntry> {
    return this.cache
  }

  async warm(): Promise<void> {
    await Promise.all(
      this.pids.map(async (pid) => {
        try {
          const entry = await fetchEntry(pid)
          this.cache.set(pid, entry)
        } catch (err) {
          this.logger.warn(
            `catalog warm: failed to fetch RSS for ${pid} — ${err instanceof Error ? err.message : String(err)}; excluded from cache`,
          )
        }
      }),
    )
    this.logger.info(
      `catalog warmed: ${this.cache.size}/${this.pids.length} entries cached`,
    )
  }

  start(): void {
    setInterval(() => {
      this.refresh().catch((err) => {
        this.logger.warn(`catalog refresh tick error: ${err instanceof Error ? err.message : String(err)}`)
      })
    }, REFRESH_INTERVAL_MS)
  }

  private async refresh(): Promise<void> {
    await Promise.all(
      this.pids.map(async (pid) => {
        try {
          const entry = await fetchEntry(pid)
          this.cache.set(pid, entry)
        } catch (err) {
          this.logger.warn(
            `catalog refresh: failed to update ${pid} — ${err instanceof Error ? err.message : String(err)}; keeping prior value`,
          )
        }
      }),
    )
  }
}

export function createRefresher(logger: { warn: (msg: string) => void; info: (msg: string) => void }): CatalogRefresher {
  const yamlPath = resolve(process.cwd(), 'podcasts.yaml')
  return new CatalogRefresher(yamlPath, logger)
}
