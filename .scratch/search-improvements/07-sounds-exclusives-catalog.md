# Adjacent: catalog the most popular Sounds-only exclusives

Status: needs-info (re-triaged 2026-07-21) — needs ~2 weeks of prod resolver
T3-query logs after [[02-provider-routing-index-probe]] lands to decide whether
the exclusives tail is a hand-curated YAML or a category crawler; data source /
popularity definition / staleness decisions all deferred until then.
Reported: 2026-07-03
Reporter: mazda (originally slice 3 of `on-demand-catalog-index`)

## What

`podcasts.json` (the shipped directory catalog) covers podcastable shows only.
Sounds-exclusive content — music mixes, some drama box sets, station-exclusive
series — has no RSS feed and stays on the slow T3 browser path. This slice adds a
curated or crawled index of the *most popular* exclusives so the common ones also
resolve fast (or at least skip the search step and go straight to a known
`/sounds/brand/<pid>` URL).

Deliberately last: the directory catalog and the routing probe shrink the problem
to a thin tail first, and we don't yet know how often this household actually asks
for exclusives.

## Open questions (why needs-info)

1. **Data source.** Options, roughly in order of preference:
   - Periodic Playwright crawl of the BBC Sounds category/collection pages
     ("Music Mixes", "Drama", featured rails) using the existing T3 browser infra
     — a nightly job harvesting `title → brand/series PID`.
   - Probe the unauthenticated RMS endpoints the Sounds web app calls (fragile,
     undocumented; spike before committing).
   - A hand-curated list of household favourites in a small YAML (zero infra,
     covers "most popular *for us*" which may be all that matters).
2. **What does "most popular" mean?** BBC-editorial popularity (featured rails) vs
   this-household popularity (log what T3 searches actually get asked for — the
   resolver already sees every query, so a couple of weeks of logs answer this
   empirically).
3. **Playability check.** An exclusive's catalog entry can't be RSS-probed; needs
   a different staleness signal (re-crawl cadence, or verify at play time and
   evict on failure).

## Suggested first step

Before building any crawler: instrument/query the resolver logs for a fortnight of
T3 search queries that the directory catalog and routing probe didn't catch. If
the tail is three shows, hand-curate them and stop. If it's broad, build the
category crawl.

## Where it lives

- `resolver/src/mergedSearch.ts:150-187` — T3 search these entries would bypass
- `resolver/src/catalog/` — where the exclusives index would sit alongside the
  podcast directory
- existing Playwright/browser infra: `resolver/src/browser.ts`

## Related

- The directory this fills the gaps of: `archive/2026-07-07-catalog-from-podcast-directory`
- [[02-provider-routing-index-probe]] — the routing probe should search this index too
