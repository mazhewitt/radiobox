import { vi } from 'vitest'
import type { Resolver } from '../../src/resolver/index.js'

/**
 * Stub Resolver for route-level tests that don't exercise the cascade itself.
 * Throws on every call so accidental cascade entry surfaces loudly. Tests that
 * DO need cascade behaviour should construct their own stub via `createResolver`
 * or use the unit-test surface in `resolverModule.test.ts`.
 */
export function makeStubResolver(): Resolver {
  return {
    resolveContent: vi.fn(async () => { throw new Error('stubResolver: resolveContent called unexpectedly') }),
    searchAudio: vi.fn(async () => { throw new Error('stubResolver: searchAudio called unexpectedly') }),
  }
}
