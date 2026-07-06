import {
  loadCatalog,
  fetchDirectory,
  parseDirectory,
  writeSnapshot,
  type CatalogEntry,
  type CatalogSource,
  type DirectoryOptions,
  type Logger,
} from './directory.js'

export type { CatalogEntry, CatalogSource } from './directory.js'

const REFRESH_INTERVAL_MS = 60 * 60 * 1_000 // 1 hour ticker
const REFRESH_MAX_AGE_MS = 24 * 60 * 60 * 1_000 // re-fetch only when the held copy is older than 24 h
// Fast cadence while degraded (source !== 'network'). The resolver shares the
// gluetun netns and starts before the VPN tunnel is usable, so the startup
// fetch loses that race on every stack restart; without a fast retry the
// catalog would stay empty until the next hourly tick.
const DEGRADED_RETRY_MS = 60 * 1_000

/**
 * Owns the in-memory podcast directory and its refresh schedule. `warm()` runs
 * the startup load (network → snapshot → empty); `start()` arms the hourly
 * ticker that re-fetches only when the held copy is >24 h old. The catalog map
 * is replaced in place on every successful load so the reference handed to
 * `setCatalogCache()` stays live across refreshes.
 */
export class CatalogRefresher {
  private readonly cache = new Map<string, CatalogEntry>()
  private readonly logger: Logger
  private readonly options: DirectoryOptions
  private lastFetchAt = 0
  private source: CatalogSource = 'empty'

  constructor(logger: Logger = console, options: DirectoryOptions = {}) {
    this.logger = logger
    this.options = options
  }

  entries(): ReadonlyMap<string, CatalogEntry> {
    return this.cache
  }

  getSource(): CatalogSource {
    return this.source
  }

  private replace(next: Map<string, CatalogEntry>): void {
    this.cache.clear()
    for (const [k, v] of next) this.cache.set(k, v)
  }

  async warm(): Promise<void> {
    const { catalog, source } = await loadCatalog(this.logger, this.options)
    this.replace(catalog)
    this.source = source
    // A degraded start (snapshot/empty) leaves lastFetchAt at 0 so the next tick
    // re-fetches immediately rather than waiting 24 h.
    this.lastFetchAt = source === 'network' ? Date.now() : 0
    this.logger.info(`catalog loaded: ${this.cache.size} entries (source: ${source})`)
  }

  start(): void {
    const arm = () => {
      const delay = this.source === 'network' ? REFRESH_INTERVAL_MS : DEGRADED_RETRY_MS
      setTimeout(() => {
        this.tick()
          .catch((err) => {
            this.logger.warn(`catalog refresh tick error: ${err instanceof Error ? err.message : String(err)}`)
          })
          .finally(arm)
      }, delay)
    }
    arm()
  }

  /**
   * One refresh tick. No-op unless the held copy is older than 24 h. A fetch
   * failure preserves the current in-memory catalog and retries next tick —
   * refresh is network-only (no snapshot fallback: we already hold entries).
   */
  private async tick(): Promise<void> {
    if (Date.now() - this.lastFetchAt < REFRESH_MAX_AGE_MS) return
    try {
      const raw = await fetchDirectory(this.options)
      const catalog = parseDirectory(raw, this.logger)
      writeSnapshot(raw, this.logger, this.options)
      this.replace(catalog)
      this.source = 'network'
      this.lastFetchAt = Date.now()
      this.logger.info(`catalog refreshed: ${this.cache.size} entries`)
    } catch (err) {
      this.logger.warn(
        `catalog refresh failed (${err instanceof Error ? err.message : String(err)}); keeping ${this.cache.size} entries`,
      )
    }
  }
}

export function createRefresher(logger: Logger): CatalogRefresher {
  return new CatalogRefresher(logger)
}
