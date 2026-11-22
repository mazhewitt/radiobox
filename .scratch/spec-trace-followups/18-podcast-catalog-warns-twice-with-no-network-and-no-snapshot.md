# The podcast catalog loader warns twice when there is no network and no snapshot

Status: ready-for-agent (2026-11-22 — behaviour already specified, resolver-only, offline-verifiable)
Priority: low (a listener notices nothing; the startup log has a redundant warning)
Reported: 2026-11-22
Reporter: claude (spec-trace run 3, `.scratch/spec-traceability/runs/run3-remaining-user-facing/podcasts/chunk-01/verdicts.json`)

## Symptom

When the resolver starts with no network and no catalog snapshot it logs two
WARN lines: "directory fetch failed ... falling back to snapshot"
(`resolver/src/catalog/directory.ts:156`) and then "no network and no
snapshot; starting with an empty catalog" (`:163`).

## What the spec says (already correct; do not edit it)

`openspec/specs/podcasts/spec.md`, scenario
`podcasts/no-network-and-no-snapshot-degrades-to-tier-3-not-failure`: the
resolver logs a single WARN and starts with an empty catalog. The design,
proposal and tasks of `2026-07-07-catalog-from-podcast-directory` say the
same, and so does the function's own "WARN once" comment. Nothing later
decided to log twice.

## What to build

One WARN on this path that carries both facts (the fetch failed, and there was
no snapshot to fall back to). The fetch-failed-but-snapshot-loaded path keeps
its existing single WARN. The behaviour (empty catalog, Tier 3 still serves)
does not change.

## Test surface

`resolver/tests/unit/` catalog directory tests: with the fetch rejecting and no
snapshot file, assert exactly one warning. Failing test first; mutation-test
it.

When done, tag the test
`// spec: podcasts/no-network-and-no-snapshot-degrades-to-tier-3-not-failure`
and record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`.

## Comments
