import { withSpan } from '../span.js'

/**
 * The single writer of the `resolver.tier1|2|3` spans.
 *
 * The content-resolution spec wants exactly one span per tier for every
 * cascade entry, whichever path it takes. Each resolver path describes its
 * entry as an ordered plan of tiers; `runTiers` walks it and emits one span per
 * entry in plan order, so the span set is a property of the plan rather than of
 * hand-placed no-op calls scattered through each branch.
 *
 * An entry is one of
 *   - a `TierRun` (below), or
 *   - a static record (`skip(...)`, `miss(...)`, or any attrs object): emitted
 *     as an instantaneous span — the tier did not run; or
 *   - a function of the walk so far, returning a record or a `TierRun`.
 *
 * A `TierRun` is the tier that actually does work: its `run` executes INSIDE
 * that tier's span so `dur_ms` times the real work, and it may fill in `attrs`
 * (outcome, miss_reason, …) before returning or throwing. `withSpan` emits from
 * its own `finally`, so a failure's classification must be written inside
 * `run`, never after it. A run's failure does not stop the walk: later entries
 * see it in `prior.failure` and pick their skip reason from it. An entry
 * function that throws aborts the walk — no further spans — and the error
 * propagates unchanged (e.g. a gate that fails before a tier ever starts).
 */
export type TierName = 'tier1' | 'tier2' | 'tier3'
export type TierAttrs = Record<string, unknown>

export interface TierRun<T> {
  attrs: TierAttrs
  run: () => Promise<T>
}

export interface TierFailure {
  tier: TierName
  error: unknown
}

export interface TierWalk<T> {
  result?: T
  failure?: TierFailure
}

export type TierEntry<T> = TierAttrs | TierRun<T> | ((prior: TierWalk<T>) => TierAttrs | TierRun<T> | Promise<TierAttrs | TierRun<T>>)

export const skip = (reason: string): TierAttrs => ({ outcome: 'skip', skip_reason: reason })
export const miss = (reason: string): TierAttrs => ({ outcome: 'miss', miss_reason: reason })

function isRun<T>(step: TierAttrs | TierRun<T>): step is TierRun<T> {
  return typeof (step as TierRun<T>).run === 'function'
}

/** Walk the plan in order, emitting one span per entry; see the module note. */
export async function runTiers<T>(plan: Array<[TierName, TierEntry<T>]>): Promise<TierWalk<T>> {
  const walk: TierWalk<T> = {}
  for (const [tier, entry] of plan) {
    const step = typeof entry === 'function' ? await entry(walk) : entry
    if (isRun(step)) {
      try {
        walk.result = await withSpan(`resolver.${tier}`, step.attrs, step.run)
      } catch (error) {
        walk.failure = { tier, error }
      }
    } else {
      await withSpan(`resolver.${tier}`, step, async () => {})
    }
  }
  return walk
}
