import { resolve } from 'node:path'
import { errorMessage } from '../fetchUtil.js'
import type { Logger } from './directory.js'

export const REFRESH_INTERVAL_MS = 60 * 60 * 1_000 // 1 hour ticker
export const REFRESH_MAX_AGE_MS = 24 * 60 * 60 * 1_000 // re-fetch only when the held copy is older than 24 h

export function isNonEmptyString(v: unknown): v is string {
  return typeof v === 'string' && v.trim().length > 0
}

/** `$envVar` when set, else `<cwd>/<fileName>`. */
export function defaultSnapshotPath(envVar: string, fileName: string): string {
  return process.env[envVar] ?? resolve(process.cwd(), fileName)
}

/** Decides the delay before the next tick from the refresher's current state. */
export interface RetryPolicy {
  delayMs(state: { source: string; failures: number }): number
}

/** Hourly while `source === 'network'`, a flat `retryMs` otherwise. */
export function flatRetryPolicy(retryMs: number): RetryPolicy {
  return {
    delayMs: ({ source }) => (source === 'network' ? REFRESH_INTERVAL_MS : retryMs),
  }
}

/** `baseMs` doubled per consecutive failure, capped at the hourly interval. */
export function backoffDelayMs(baseMs: number, failures: number): number {
  return Math.min(baseMs * 2 ** failures, REFRESH_INTERVAL_MS)
}

/** Hourly while healthy (network, no failures), exponential backoff otherwise. */
export function backoffRetryPolicy(baseMs: number): RetryPolicy {
  return {
    delayMs: ({ source, failures }) =>
      source === 'network' && failures === 0 ? REFRESH_INTERVAL_MS : backoffDelayMs(baseMs, failures),
  }
}

/**
 * Shared shape of the in-memory snapshot refreshers: a PID/feed-keyed map that
 * is replaced IN PLACE (so a captured `entries()` reference stays live), a
 * source label, and a self-rearming `setTimeout` ticker whose delay comes from
 * the injected `RetryPolicy`. A tick is a no-op unless the held copy is older
 * than `REFRESH_MAX_AGE_MS`; otherwise it runs the subclass's `refresh()`.
 */
export abstract class SnapshotRefresher<T, S extends string> {
  protected readonly cache = new Map<string, T>()
  protected lastFetchAt = 0
  protected source: S
  /** Consecutive failed refreshes; only meaningful to policies that read it. */
  protected failures = 0

  constructor(
    protected readonly logger: Logger,
    initialSource: S,
    private readonly retryPolicy: RetryPolicy,
    private readonly tickErrorPrefix: string,
  ) {
    this.source = initialSource
  }

  entries(): ReadonlyMap<string, T> {
    return this.cache
  }

  getSource(): S {
    return this.source
  }

  protected replace(next: Map<string, T>): void {
    this.cache.clear()
    for (const [k, v] of next) this.cache.set(k, v)
  }

  abstract warm(): Promise<void>

  /** The load: fetch, replace, update source/lastFetchAt/failures. */
  protected abstract refresh(): Promise<void>

  start(): void {
    const arm = () => {
      const delay = this.retryPolicy.delayMs({ source: this.source, failures: this.failures })
      setTimeout(() => {
        this.tick()
          .catch((err) => {
            this.logger.warn(`${this.tickErrorPrefix}: ${errorMessage(err)}`)
          })
          .finally(arm)
      }, delay)
    }
    arm()
  }

  /** One refresh tick. No-op unless the held copy is older than 24 h. */
  protected async tick(): Promise<void> {
    if (Date.now() - this.lastFetchAt < REFRESH_MAX_AGE_MS) return
    await this.refresh()
  }
}
