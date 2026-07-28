# A supplementary catalogue index: the BBC /programmes A–Z player slice

**Naming, up front, because it is easy to get wrong:** this is a second *lookup*
index, NOT a second Tier 1 source. In this system "Tier 1" names a playback path
— a candidate carrying `source: "tier1"` is played by parsing its RSS feed — and
these entries have no feed. Everything matched here is emitted as a
`source: "tier3"` candidate that plays through `brandEpisode.ts`, is excluded
from `tier1_count`, and is not eligible for the deterministic-clear Tier 1
short-circuit.

## Why

`podcasts.json` — the shipped Tier 1 catalog — carries **1,004 entries and covers
podcastable shows only**. The titles this household actually asks for are missing
from it: `Today`, `PM`, `The World at One`, `The World This Weekend` and
`BBC News` have no podcast feed (RSS HEAD 404 for each) and are simply absent.
Replaying the programme README's prod evidence table through the real directory
at the 0.9 threshold sends **8 of 11 utterances to Spotify, four of them
unambiguously BBC**. So "no BBC match" is not yet evidence of "not on the BBC",
and [[02-provider-routing-index-probe]]'s Spotify-elimination default cannot be
enabled until a broader BBC index exists.

The BBC `/programmes` A–Z **player slice** is that index, and it is machine
readable — no browser, no auth, no undocumented endpoint:
`GET /programmes/a-z/by/<letter>/player.json?page=N`, 30 per page, 27 letters.

Measured 2026-07-28 (full 523-request crawl, diffed against a live
`podcasts.json`):

```
A-Z player slice, all letters              15,251
  radio brand+series rows                   6,143
    − duplicate PIDs across letters           878
  unique radio brand+series                 5,265   (4,032 brand / 1,233 series)
    − already in podcasts.json (PID/title)    916
  NET NEW                                   4,349   (4,294 distinct titles)
```

**A 5.3× expansion of the catalog**, and it contains all five of the missing
titles above. The two sets are complementary rather than nested — 100 of the
1,004 directory entries are absent from the player slice entirely — which is one
of the reasons this index must not be merged into `catalogCache`.

The prerequisite that made this worth building is merged and exercised, though
not yet archived: a brand PID is a catalogue node, not a playable address, and
`brand-episode-play-resolution` resolves one to a playable VPID at play time via
the `/programmes` JSON API. Its code is in `resolver/src/resolver/brandEpisode.ts`
and this change depends on it at runtime, but the change itself is still open in
`openspec/changes/` with task 5.11 outstanding — a human has yet to play one
recovered brand end to end on the dev VM. So the dependency is on merged,
test-covered code, not on an archived capability; if that human check finds a
problem, the play path for every candidate this index produces is affected. Sampled over 300 net-new entries, **95.7% resolve
to a playable episode** through that path (65.3% before its `children.json`
fallback landed). At 65% this index would have been a third dead weight; at 96%
it is close to what the player slice claims.

Source issue: `.scratch/search-improvements/07-sounds-exclusives-catalog.md`,
step 3. Steps 1 (play-time brand resolution) and 2 (sizing) are done.

## What Changes

- **New builder** `resolver/src/catalog/programmesIndex.ts`: parse A–Z
  `player.json` pages into a PID-keyed index of radio brands and series, applying
  the four rules the sizing measurement produced (below). Pure functions, no
  network.
- **New crawler + refresher**: 523 spaced requests, reusing
  `CatalogRefresher`'s `network → snapshot → empty` ladder, 24 h max-age and
  hourly ticker. The crawl SHALL NOT sit on the startup path — warm from
  snapshot, crawl in the background.
- **Consumed by the merged on-demand path as a second lookup leg**, kept
  strictly SEPARATE from `catalogCache`: membership of `catalogCache` is itself
  the claim that an RSS feed exists, and these entries have none. A match here
  produces a `source: "tier3"` candidate with href `/sounds/brand/<pid>` that
  plays through `brandEpisode.ts`, not through RSS. The href shape is the same
  for a `series` as for a `brand` — verified live 2026-07-28, `m000j2tz`,
  `m000fp5h` and `p07snlvs` (all series) resolve through
  `resolveBrandEpisodeVpid` in 245–398 ms, because it works from the PID against
  the `/programmes` API and never inspects the href.

The four build rules, each measured rather than assumed:

1. **Dedup by PID.** 878 of 6,143 rows are the same PID under more than one
   letter; un-deduped the index is 14% redundant and the scorer sees exact-title
   ties carrying no information.
2. **Read the nested `programme.title`, which is already un-inverted.** Only the
   outer A–Z display `title` is inverted (`"Pact, The"`); 1,713 radio rows differ
   between the two. This deletes the planned un-inverter and its edge cases.
3. **Keep the `ownership.service.type === 'radio'` filter.** The 285 unique
   null-ownership brands/series are TV bulletins, sport, trailers and
   foreign-language World Service output; the null is real in the source
   (`/programmes/<pid>.json` agrees), not a crawl artefact.
4. **Carry a tie-break.** 52 titles map to more than one PID inside the net-new
   set, which PID-dedup does not resolve. Prefer `brand` over `series` (decided
   at triage), then the more recent `first_broadcast_date`. Cheap at build time;
   expensive at play time, where a confident wrong match *plays*.

## Impact

- Affected specs: `content-resolution` (new requirement), `podcasts` (the
  directory's "only source consulted by the Tier 1 leg" clause is scoped).
- Affected code: `resolver/src/catalog/` (new module + refresher wiring),
  `resolver/src/mergedSearch.ts` (second lookup leg), resolver startup.
- No cross-service HTTP contract change: the orchestrator sees the same
  candidate shape it sees today.
- Deployment: one new snapshot file, a single-FILE bind mount like
  `catalog-snapshot.json`, so `writeSnapshot`'s in-place-overwrite rule applies.
