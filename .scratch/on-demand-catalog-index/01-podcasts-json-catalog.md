# Catalog slice 1: replace the 4-show curated catalog with the BBC podcast directory

Status: promoted → `openspec/changes/catalog-from-podcast-directory/` (2026-07-03; file kept because slices 2 and 3 link here)
Reported: 2026-07-03
Reporter: mazda (from the UX journey-map session; slice 1 of 3 in this directory)

## What

The resolver's T1 catalog is 4 hand-picked shows in `resolver/podcasts.yaml`. Every
other programme request pays the worst path in the system: 8–15 s of silent T3
Playwright search, then a best-guess play. The BBC still publishes a full podcast
directory as plain unauthenticated JSON:

- **URL:** `https://www.bbc.co.uk/podcasts.json` (~675 KB)
- **Verified 2026-07-03:** 1,009 shows; every entry has a working RSS `feedUrl`
  (`https://podcasts.files.bbci.co.uk/<pid>.rss`); fields include `title`,
  `shortTitle` (= PID), `description`, `networkId`, `genres`, `frequency`,
  `lastPublishDate`, `liveItems`
- 247 shows published in the last 30 days; the rest are still-resolvable archive
- Only 3 duplicate titles in the whole set (World Business Report, More or Less,
  From Our Own Correspondent — each a Radio 4 vs World Service edition)

Swapping this in for `podcasts.yaml` turns nearly every speech-programme request
into a ~50 ms T1 RSS resolution — the same feel as live radio — instead of T3.

## Approach

- Fetch `podcasts.json` at startup and re-fetch daily (piggyback on the existing
  `CatalogRefresher` loop in `resolver/src/catalog/refresher.ts:132` — it already
  ticks hourly; the directory fetch can run on every Nth tick).
- **Do not RSS-warm all 1,009 entries.** `CatalogRefresher::warm()` currently
  fetches RSS for each catalog entry at startup; that's fine for 4, not for 1,009.
  Store the directory as the match corpus and fetch a show's RSS lazily at play
  time (or warm only the N most recently played).
- Match against `title` with the existing `scoreTitle()` token-overlap scoring
  (`resolver/src/mergedSearch.ts:42-77`, `HIGH_CONFIDENCE = 0.9`), plus a phonetic
  pass (e.g. Double Metaphone) so a misheard "moral less" still finds
  *More or Less*. Phonetic hits should score below exact-token hits so they can
  trigger the confirm-the-guess flow rather than auto-play.
- Duplicate titles: prefer the entry with the most recent `lastPublishDate`, or
  bias by `networkId` (radio4 > worldserviceradio) — only 3 cases, low stakes.
- Keep `podcasts.yaml` as an override/pin list if useful, or delete it.
- T3 stays as the fallback tier for anything not in the directory (Sounds
  exclusives — see [[03-sounds-exclusives-catalog]]).

## Caveats

- `podcasts.json` covers *podcastable* shows only. Sounds-exclusive content
  (music mixes, some drama box sets) is not in it — that's slice 3, not this one.
- The endpoint is public but undocumented; treat a fetch failure as "keep the
  previous snapshot" (same posture as the existing refresher's keep-prior-on-error
  behaviour). Persist the last good snapshot so a restart during a BBC outage
  doesn't empty the catalog.

## Test surface

- Catalog load: parse a fixture copy of `podcasts.json`, assert entry count and
  field mapping.
- Matching: "in our time" → b006qykl-equivalent PID at ≥0.9; phonetic case
  ("moral less" → More or Less) scores in the confirm band, not auto-play;
  duplicate-title case picks the fresher edition.
- Refresh failure: fetch error keeps prior snapshot.

## Where it lives

- `resolver/podcasts.yaml` — current 4-entry catalog (to be replaced/demoted)
- `resolver/src/catalog/refresher.ts:97-154` — warm + hourly refresh loop
- `resolver/src/mergedSearch.ts:42-77, 150-187` — T1 scoring and T3 merge
- `resolver/src/resolver/candidatePick.ts` — candidate selection

## Related

- [[02-provider-routing-index-probe]] — consumes this catalog for BBC-vs-Spotify routing
- [[03-sounds-exclusives-catalog]] — covers what this directory misses
