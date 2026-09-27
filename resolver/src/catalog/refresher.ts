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
import { errorMessage } from '../fetchUtil.js'
import { SnapshotRefresher, flatRetryPolicy } from './snapshotRefresher.js'

export type { CatalogEntry, CatalogSource } from './directory.js'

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
export class CatalogRefresher extends SnapshotRefresher<CatalogEntry, CatalogSource> {
  private readonly options: DirectoryOptions

  constructor(logger: Logger = console, options: DirectoryOptions = {}) {
    super(logger, 'empty', flatRetryPolicy(DEGRADED_RETRY_MS), 'catalog refresh tick error')
    this.options = options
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

  /**
   * The refresh a stale tick runs (the 24 h gate lives in the base). A fetch
   * failure preserves the current in-memory catalog and retries next tick —
   * refresh is network-only (no snapshot fallback: we already hold entries).
   */
  protected async refresh(): Promise<void> {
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
        `catalog refresh failed (${errorMessage(err)}); keeping ${this.cache.size} entries`,
      )
    }
  }
}

export function createRefresher(logger: Logger): CatalogRefresher {
  return new CatalogRefresher(logger)
}
