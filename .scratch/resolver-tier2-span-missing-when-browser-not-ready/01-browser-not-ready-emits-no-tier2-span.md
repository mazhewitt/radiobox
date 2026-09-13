# A not-ready browser on the tier3 path yields no `resolver.tier2` span at all

Status: ready-for-agent (filed 2026-09-13 from `brand-episode-play-resolution` task 3b.7 at archive time)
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
