/**
 * Shapes of BBC Sounds hrefs, shared by the modules that have to tell them
 * apart.
 *
 * This lives in its own dependency-free module rather than in `mergedSearch.ts`
 * (its original home) because `cascade.ts` needs the same pattern and importing
 * it from there would drag in the catalog, the scorer and Playwright types —
 * and `mergedSearch.js` is mocked at module scope in the cascade's own unit
 * tests, so the constant would vanish under the mock. The alternative, a second
 * copy of the literal in `cascade.ts`, silently drifts the first time either
 * side is tightened; nothing would catch it, because the two files' test suites
 * are independent.
 */

/**
 * A brand page: `/sounds/brand/<pid>`. Capture group 1 is the pid.
 *
 * Worth knowing at every call site: a brand is a catalogue node, not a playable
 * address — `/sounds/brand/<pid>` does not reliably render for the VPID
 * extractor (1 success in 10 attempts, measured 2026-07-27), which is why
 * brand candidates are resolved to a child episode via the Programmes JSON API
 * instead. See `resolver/src/resolver/brandEpisode.ts`.
 */
export const BRAND_HREF_RE = /^\/sounds\/brand\/([a-zA-Z0-9]+)$/
