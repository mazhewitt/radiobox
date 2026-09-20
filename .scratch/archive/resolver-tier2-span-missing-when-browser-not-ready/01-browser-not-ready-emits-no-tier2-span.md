# A not-ready browser on the tier3 path yields no `resolver.tier2` span at all

Status: done (implemented 2026-09-20; candidate path only — the search-path gap is `02`)
Reported: 2026-07-29 (dismissed as out of scope in that change's review; never filed)
Reporter: claude (adversarial review of `brand-episode-play-resolution`)

## What

On the browser VPID-extraction path (a `source: "tier3"` candidate whose href
is not a brand, or a brand whose `/programmes` JSON attempt fell through), the
`ensureBrowserReady` gate throws **before** the `resolver.tier2` span is opened.
The turn surfaces correctly as 503 `browser_unavailable`, but the span stream
for that turn stops at `resolver.tier3` — there is no `resolver.tier2` span
with `ok: false`, so a waterfall or a DuckDB query over the archive cannot
tell "tier2 never ran because the browser was down" from "tier2 was never
reached for some other reason".

This predates `brand-episode-play-resolution` — the gate has always thrown
before the tier2 span — and that change deliberately left the error path
byte-identical (its 3b.2 pinned the 503 kind and nothing else). It was
dismissed there as out of scope and is filed here so it is not lost.

## Spec it violates

`content-resolution` → "Resolver emits tier cascade spans uniformly across all
entry points". The requirement's point is that every entry point emits the
same span shape for the same cascade; a gate that throws outside the span is
the one place that promise does not hold.

## Where it lives

- `resolver/src/resolver/cascade.ts` — `resolveAudioByCandidate`, the
  `ensureBrowserReady` / `getPage()` call before the tier2 leg.
- Test surface: `resolver/tests/` cascade span tests (the existing
  "measures the brand JSON lookup inside the tier3 span" timing test is the
  nearest sibling — same fixture shape, assert on the emitted span list).

## Fix shape

Open the `resolver.tier2` span before the readiness gate (or wrap the gate in
it) so a not-ready browser emits `resolver.tier2 ok:false attrs.outcome:
"browser_unavailable"` and *then* rethrows. The HTTP response must stay 503
`browser_unavailable` — 3b.2's test pins that and must stay green. Verify
with a test that boots the cascade with a browser stub that reports not-ready
and asserts the span list contains exactly one `resolver.tier2` with
`ok: false`.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done** for the tier-3
  candidate path. Shape differs from the sketch above: the spec
  (`content-resolution` "spans uniformly", outcome ∈ win/miss/skip) rules out
  `outcome:"browser_unavailable"`, so the catch now emits
  `resolver.tier2 {outcome:"skip", skip_reason:"browser_unavailable"}` before the
  503 rethrow; `tried` stays empty; span order for the case is
  tier1(skip) → tier3(ok:false) → tier2(skip). Test extended in
  `resolverModule.test.ts` ("returns browser_unavailable when getBrowserStatus is
  not ready"): RED `expected ['resolver.tier1','resolver.tier3'] to deeply equal
  …(3)`, GREEN after; mutation-checked (deleting the emit → 1 failed / 23 passed).
  `make test-local` EXIT=0; `contracts/` unchanged. Critic finding filed as `02`:
  `resolveAudioBySearch` gates VPN + browser before ANY tier span.
