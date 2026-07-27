# Adjacent: catalog the most popular Sounds-only exclusives

Status: ready-for-triage (re-scoped 2026-07-27) — **promoted from "adjacent" to
the gate on stage 1's Spotify default**, and open question 1 (data source) is
answered: the BBC `/programmes` A–Z JSON index. See the 2026-07-27 comment. The
"wait two weeks for T3 logs" plan is superseded — the index turns out to be
enumerable, so there is no tail to measure first. Remaining open: which slice of
15k titles to keep, and refresh cadence.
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

## Comments

**2026-07-27 — data source found and measured; this is now the gate on stage 1.**

Why it got promoted: replaying the programme README's prod evidence table through
the real 1,004-entry `podcasts.json` at the 0.9 threshold sends 8 of 11 utterances
to Spotify, four of them unambiguously BBC. `Today`, `PM`, `The World at One`,
`The World This Weekend` and `The News Quiz` are all **absent** from
`podcasts.json` — they have no podcast feed (RSS HEAD 404 for each). So "no BBC
match" is not yet evidence of "not on the BBC", and
[[02-provider-routing-index-probe]]'s elimination default can't be enabled until
this index exists.

**The source: the BBC `/programmes` JSON API** — machine-readable, no browser, no
auth.

- `GET /programmes/<pid>.json` → brand metadata (title, synopses, ownership).
  Verified: `b006qskw` = PM, `p002vsmz` = BBC News.
- `GET /programmes/a-z/by/<letter>/player.json` → the **"player" slice**, i.e.
  everything currently available to play. Paginated, 30/page, `?page=N`.

Measured 2026-07-27, all 27 letters (26 + `@`):

```
total player-slice titles: 15,257    pages @30: 523
composition (letters p+t, 3,210 sampled): radio 2,370 (74%) · tv 698
                                          bbc_radio_four alone 1,286
                                          brand 1,401 · series 477 · episode 1,332
```

It contains exactly what `podcasts.json` misses:

```
PM                      b006qskw   BBC Radio 4
Today                   b006qj9z   BBC Radio 4
The World This Weekend  b006qnz4   BBC Radio 4
BBC News                p002vsmz   BBC World Service
```

A 523-request crawl, politely spaced, is ~1–2 minutes — the same shape of job
`resolver/src/catalog/refresher.ts` already does for `podcasts.json`, so it can
reuse the fetch/snapshot/parse seam rather than needing new infra. **No Playwright
crawl needed** — option 1 in the old open-questions list is obsolete, and so is the
"probe undocumented RMS endpoints" option.

**A fifth caveat, learned the hard way on 2026-07-27 and the most important of
them: brand PIDs are not playable.** Building "play the news" against the BBC
News brand `p002vsmz` failed in prod-shaped testing — `/sounds/play/p002vsmz`
returns 404, a brand has no media of its own, and the resolver's tier3 path
cannot extract a VPID from a brand page. It only worked once retargeted to the
*series* underneath it (`p02nq0gn`, Global News Podcast), which has an RSS feed.

That matters here because the A–Z index is **1,401 brands / 477 series / 1,332
episodes** in the sampled letters — so a naive import would fill the catalog with
brand PIDs that score beautifully and then fail to play. Either the index must
resolve each brand to a playable child at build time, or the resolver needs
brand→latest-episode resolution before this index is usable. Neither exists
today. This probably reshapes the "which slice to keep" question below more than
anything else in this file.

**Four further caveats to design around:**

1. **Mixed TV and radio.** Filter `ownership.service.type == 'radio'` (~11k of 15k).
2. **Mixed granularity.** brands, series AND one-off episodes in one list. Probably
   keep brand + series and drop bare episodes, or the index fills with individual
   programmes competing with their own parent.
3. **Inverted titles.** Entries appear as `"Pact, The"`, `"P Word, The"`. Must be
   un-inverted before scoring or every "The X" query scores badly.
4. **It's a churn index and still has holes.** `The News Quiz` and `The World at
   One` are not in the player slice right now (seasonal / between availability
   windows). So even at 15k, "no match" means "probably not on the BBC", not
   "certainly not" — worth knowing before the elimination default leans on it.

No service-side filter exists (`?service=bbc_radio_fourfm` is ignored — total is
unchanged), so the whole slice has to be fetched and filtered locally.

## Related

- Gates: [[02-provider-routing-index-probe]]'s Spotify elimination default
- The directory this fills the gaps of: `archive/2026-07-07-catalog-from-podcast-directory`
- [[02-provider-routing-index-probe]] — the routing probe should search this index too
