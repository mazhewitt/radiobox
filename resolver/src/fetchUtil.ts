/**
 * Shared error-text and fetch-timeout helpers (architecture-debt-survey 08, R2).
 */

/** The `err.message` of an Error, else `String(err)`. */
export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

export interface FetchWithTimeoutOptions extends Omit<RequestInit, 'signal' | 'headers'> {
  timeoutMs: number
  headers?: Record<string, string>
  /** When set, sent as the `X-Radiobox-Turn` header. */
  turnId?: string
  /** A caller signal; aborting it aborts the fetch as well as the timeout. */
  signal?: AbortSignal
  /** Injected fetch (tests); defaults to the global `fetch` looked up per call. */
  fetchImpl?: typeof fetch
}

/**
 * `fetch` under an AbortController timeout. The timer stays armed until the
 * optional `consume` step (e.g. `r => r.json()`) settles, so a site that used to
 * read the body inside its timeout keeps doing so. A timeout rejects exactly as
 * the hand-rolled copies did: the fetch rejects with the abort reason
 * (`AbortError`).
 */
export async function fetchWithTimeout(url: string, options: FetchWithTimeoutOptions): Promise<Response>
export async function fetchWithTimeout<T>(url: string, options: FetchWithTimeoutOptions, consume: (res: Response) => Promise<T>): Promise<T>
export async function fetchWithTimeout<T>(
  url: string,
  options: FetchWithTimeoutOptions,
  consume?: (res: Response) => Promise<T>,
): Promise<Response | T> {
  const { timeoutMs, headers, turnId, signal: callerSignal, fetchImpl, ...init } = options
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  const signal = callerSignal ? AbortSignal.any([controller.signal, callerSignal]) : controller.signal
  const finalHeaders = turnId ? { ...headers, 'X-Radiobox-Turn': turnId } : headers
  try {
    const res = await (fetchImpl ?? fetch)(url, {
      ...init,
      signal,
      ...(finalHeaders ? { headers: finalHeaders } : {}),
    })
    return consume ? await consume(res) : res
  } finally {
    clearTimeout(timer)
  }
}
