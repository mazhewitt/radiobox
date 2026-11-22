# A failed Tier 3 search is swallowed without a log line

Status: done (implemented 2026-11-22) — was: ready-for-agent (2026-11-22 — behaviour already specified, resolver-only, offline-verifiable, no response-shape change)
Priority: low (a listener notices nothing; an operator loses the reason)
Reported: 2026-11-22
Reporter: claude (spec-trace run 2, `.scratch/spec-traceability/runs/run2-content-and-skills/content-resolution/chunk-01/verdicts.json`)

## Symptom

On the merged on-demand search path, a Tier 3 failure (browser crash, network
error, a BBC geo-block during the Sounds search) is turned into "zero Tier 3
candidates" with nothing logged. In the "merged audio search" log line and the
`resolver.tier3` span it is indistinguishable from a genuine miss. Someone
chasing "it couldn't find X" cannot tell a broken Tier 3 from a real no-result.

## Cause

`resolver/src/mergedSearch.ts:538`: `tier3Search(...).catch(() => [])`. The
catch was written in the same commit as the scenario (`6287a561`) and its
comment gives an unrelated reason; nothing decided that Tier 3 failures should
be silent.

## What the spec says (already correct; do not edit it)

`openspec/specs/content-resolution/spec.md`, scenario
`content-resolution/network-proxy-failure-triggers-fallback`: the resolver logs
the failure reason, then continues with the other tier.

## What to build

Keep the behaviour (a Tier 3 failure still counts as zero candidates and the
search continues with Tier 1). Add the failure reason to the logs: a warning
when the catch fires, and mark the `resolver.tier3` span so its outcome is not
`miss` for a failure (follow how the live-radio cascade records a failed tier
in `resolver/src/resolver/cascade.ts`). No response body changes, so the
`contracts/resolver/` fixtures must not change.

## Test surface

`resolver/tests/unit/` merged-search tests: make the Tier 3 leg reject and
assert the candidates still come back from Tier 1, that the reason is logged,
and that the span outcome distinguishes failure from miss. Failing test first;
mutation-test it (restore the silent catch, confirm red).

When done, tag the test `// spec: content-resolution/network-proxy-failure-triggers-fallback`
and record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).

## Comments

- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): A failed Tier 3 search is now logged at warn (query and reason) and the `resolver.tier3` span is `ok:false`, `outcome:'miss'`, `miss_reason:'search_failed'`, `error:<reason>`. A failure still counts as zero candidates and Tier 1 still runs. The reason travels on the internal optional `MergedResult.tier3Failure`; response shape and `contracts/` unchanged.
  - Critic finding fixed, not rebutted: production wired only `info`, so the warn fell back to info. `ResolverLog.warn` is now required (resolver/src/resolver/index.ts), production passes `app.log.warn` (resolver/src/index.ts), the `?? log.info` fallback is gone (searchAudio.ts), and span_propagation.test.ts passes `warn`. Removing the prod wiring fails `tsc` with TS2741, and `npm run build` runs in `make test-local`.
  - Tests: mergedSearch.test.ts (failing Tier 3 counts as zero candidates, keeps Tier 1, carries reason; succeeding carries none), searchAudioLog.test.ts (warns with query and reason; no warn when not failed), resolverModule.test.ts (tier3 span marked failed, tier1 candidates still returned). Tagged, ledger rows added (mutation-verified), scenario dropped from traceability/baseline.txt.
  - Mutation: 5 mutations inside the diff, all red. Gate: `make test-local` EXIT=0. Nothing deferred.
