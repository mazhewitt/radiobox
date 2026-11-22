import { AsyncLocalStorage } from 'node:async_hooks'
import { performance } from 'node:perf_hooks'

export interface SpanLog {
  info(obj: object, msg?: string): void
}

interface SpanContext {
  turnId: string
  origin: 'inherited' | 'self'
  log: SpanLog
}

const als = new AsyncLocalStorage<SpanContext>()

export function currentTurnId(): string | undefined {
  return als.getStore()?.turnId
}

/**
 * Called from the onRequest Fastify hook. Runs `fn` (the done callback) inside
 * the ALS scope so all subsequent async continuations in this request inherit
 * the turn_id context.
 */
export function runWithTurnId(
  turnId: string,
  origin: 'inherited' | 'self',
  log: SpanLog,
  fn: () => void,
): void {
  als.run({ turnId, origin, log }, fn)
}

/**
 * Wrap an async operation in a radiobox.span/v1 span.
 *
 * Passes `attrs` by reference: callers may mutate it inside `fn` before the
 * span is emitted (useful for capturing values only known after the call, e.g.
 * poll_count, outcome).
 */
export async function withSpan<T>(
  stage: string,
  attrs: Record<string, unknown>,
  fn: () => Promise<T>,
  opts?: { okWhen?: (result: T) => boolean },
): Promise<T> {
  const ctx = als.getStore()
  const tStartUnixNs = Date.now() * 1_000_000
  const monoStart = performance.now()
  let ok = false
  try {
    const result = await fn()
    // Opt-in: a resolved result can still be a failure (e.g. a poll timeout).
    ok = opts?.okWhen ? opts.okWhen(result) : true
    return result
  } catch (err) {
    ok = false
    throw err
  } finally {
    const durMs = Math.round(performance.now() - monoStart)
    const log: SpanLog = ctx?.log ?? { info: (obj) => process.stderr.write(JSON.stringify(obj) + '\n') }
    log.info({
      ts: new Date(tStartUnixNs / 1_000_000).toISOString(),
      schema: 'radiobox.span/v1',
      turn_id: ctx?.turnId ?? '',
      component: 'resolver',
      stage,
      t_start_unix_ns: tStartUnixNs,
      dur_ms: durMs,
      ok,
      // Copy at emit time: never mutate the caller's attrs object.
      attrs: ctx?.origin === 'self' ? { ...attrs, turn_id_origin: 'self' } : attrs,
    })
  }
}
