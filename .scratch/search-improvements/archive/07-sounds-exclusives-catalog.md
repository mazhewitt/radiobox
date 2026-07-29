# Adjacent: catalog the most popular Sounds-only exclusives

Status: done (implemented 2026-07-28, human check passed the same day — an
index-only title played end to end on the dev VM; see the final comment)
— **the gate on stage 1's Spotify
default**. All three original open questions are now closed: the data source is
the BBC `/programmes` A–Z JSON index (D8), the slice and the refresh cadence were
decided at triage (see the "triaged" comment below). The "wait two weeks for T3
logs" plan is superseded — the index is enumerable, so there is no tail to
measure first.

**Task zero is DONE (2026-07-28)** — play-time brand→episode resolution shipped
as `openspec/changes/brand-episode-play-resolution/`, verified on the dev VM:
the five brands that previously failed (PM, Today, TWTW, Take It From Here, Waco)
now resolve 5/5, against 1/10 before. **Step 2 (sizing) is DONE (2026-07-28)** —
the index adds **4,349 net-new entries**, 5.3× the catalog, and changed four of
the planned build rules. **Step 3 is DONE (2026-07-28)** as
`openspec/changes/sounds-programmes-index/` — builder, crawler/refresher, deploy
plumbing and merged-path wiring all landed across four iterations, verified
running on the dev VM, and the human check passed the same day — an index-only
title played end to end. The change is ready to archive.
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

## First steps

Rewritten 2026-07-27 after triage closed the open questions. The original plan —
wait a fortnight for T3 query logs to size the tail — is superseded: the index is
enumerable, so there is no tail to measure first.

1. ~~**Play-time brand→episode resolution (D12).**~~ **Done 2026-07-28** — see the
   comment at the end of this file. It took two requests, not one:
   `episodes/last.json` gives the child episode, and `playlist.json` gives the
   VPID that MediaSelector wants, which removes the browser from the brand path
   entirely rather than merely redirecting it.
2. ~~**Size the win.**~~ **Done 2026-07-28 — the answer is 4,349 net-new entries**,
   a 5.3× expansion of the 1,004-entry catalog. Four build rules changed as a
   result; see the sizing comment at the end of this file before writing any code.
3. **Then build**, per the slice decided at triage (radio brands + series, bare
   episodes dropped, titles un-inverted) — and keep it OUT of `catalogCache`,
   whose membership is itself the claim that an RSS feed exists. **Started
   2026-07-28**: the builder is in; crawler and wiring follow. See the last
   comment in this file.

Superseded hypotheses, recorded so nobody re-tests them: a geofence, and a
live/rolling-vs-discrete split. Both were measured and killed — documentaries and
archive comedy fail brand resolution exactly like the daily news strands, and the
search path resolves fine through the same browser, VPN and session.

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

**A fifth caveat, and the most important one: a brand PID is not a playable
address.** This surfaced building "play the news" — the BBC News brand
`p002vsmz` failed in prod-shaped testing, which is why that vocabulary entry
points at the Global News Podcast series instead (D9).

Measured against the dev VM's resolver on 2026-07-27 (VPN connected,
`detected_country: GB`, Sounds session authenticated, browser warm):

```
resolve by BRAND pid  →  /sounds/brand/<pid>   1 success / 10 attempts
    b006qnz4 The World This Weekend  resolved once, then failed twice on retry
    b006qskw PM · b006qj9z Today · p002vsmz BBC News        failed
    b08zxctj Waco (doc series) · b00cf9wv Take It From Here (archive comedy)
    m0025c0k The Naked Week (weekly) · m000qztv Naga Munchetty (daily)
    m001n63s Wake Up with Radio Wales (daily) · p0376pcf A Name to Remember (WS doc)
                                                          all failed

resolve by SEARCH     →  /sounds/play/<vpid>   works
    "play the news quiz" → b018g262, source tier3, playing
```

Every failure is the same error: `page.goto: Navigation to
"https://www.bbc.co.uk/sounds/brand/<pid>" is interrupted by another navigation
to "about:blank"`.

**The discriminator is URL shape, not content type.** Two hypotheses were tested
and killed: a geofence (VPN reports GB and the search path resolves fine through
the same browser and session) and a live/rolling-vs-discrete split (documentaries
and archive comedy fail exactly like the daily news strands). What survives is
that `/sounds/brand/<pid>` does not reliably render a scrapeable page, while
`/sounds/play/<vpid>` does — so a *brand* is a catalogue node, not an address you
can play.

Why that matters here more than anything else in this file: the A–Z index is
**1,401 brands / 477 series / 1,332 episodes** across the sampled letters, and
brand PIDs are exactly what it would hand the resolver. Importing them wholesale
fills the catalog with entries that score 1.0 and then fail the turn — strictly
worse than not matching them at all, because a no-match falls through to search
(which works) whereas a confident-but-unplayable match does not.

So the index needs one of: a build-time resolution of each brand to a playable
child, a resolver-side brand→latest-episode step, or a build-time playability
check that simply drops what won't resolve. Note the podcast directory sidesteps
this entirely by carrying a feed URL per entry — that is the property this index
lacks, and it is the whole difficulty.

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

**2026-07-27 (triage) — remaining questions closed; ready for an agent.**

**Decision: keep radio brands and series, typed — ~6–7k entries.** Filter
`ownership.service.type == 'radio'` (~11.3k of 15,257), then keep `brand` and
`series` and drop bare episodes (~4.7k). Un-invert titles (`"Pact, The"` →
`"The Pact"`) before the phonetic encode, or every "the X" query scores badly.
Store the entry kind, so the scorer can prefer a brand over a series.

Note this deliberately keeps brands **despite** the fifth caveat above. Dropping
them is not an option: `PM` (`b006qskw`), `Today` (`b006qj9z`) and
`The World This Weekend` (`b006qnz4`) are all brands, and they are the titles
this whole index exists to supply. So brand-unplayability is a **prerequisite to
solve**, not a filter to apply — see the next section.

Rejected: keeping bare episodes for recall. They would compete with their own
parent brand inside the ≥0.9 band, and a wrong confident match *plays* the wrong
thing — the play path's error is louder than the elimination path's. Also
rejected: a separate presence-only set for the elimination check; two structures
and two thresholds is not worth the marginal recall until we've seen the ≥0.9
path miss in prod.

**Decision: refresh reuses `CatalogRefresher`'s existing shape** — 24 h max-age,
hourly ticker, `network → snapshot → empty` ladder, and the "0 usable entries is
a soft failure, don't clobber the snapshot" guard from `loadCatalog`. One new
constraint: 523 spaced requests must **never** sit on the startup path. Warm from
snapshot, crawl in the background. The in-place-overwrite rule in `writeSnapshot`
applies to the new snapshot too — it will be a single-FILE bind mount, so an
atomic rename would detach the container's view from the host file.

### Task zero: brand → playable child, measured and cheap

The fifth caveat says brand→latest-episode resolution doesn't exist and the index
is unusable without it. The capability does exist on the same `/programmes` API
the index comes from, and it is **one request, no browser**:

```
GET /programmes/<brand-pid>/episodes/last.json     → 200
```

Verified live 2026-07-27 against `b006qskw` (PM):

```
broadcasts[0].programme.pid          m002zhnx
                        .type        episode
                        .media_type  audio
                        .available_until   2026-08-26T18:00:00+01:00
                        .is_available_mediaset_pc_sd  true
```

`children.json` (paginated, `total: 6216` for PM) is the fuller listing if a
specific episode is ever wanted; `last.json` is the right one for "play PM".

**Resolve at play time, not at build time.** Episodes churn daily and carry an
`available_until`, so a child PID baked into the index at crawl time would be
stale within a day and expired within a month. That also keeps the index rows
uniform — a brand row stays a brand row, and one extra request is paid only on
the turns that actually play a brand.

This retires the workaround in D9: "the news" had to be retargeted from the BBC
News brand `p002vsmz` to the series `p02nq0gn` precisely because this step was
missing. Once it exists, the brand target becomes viable again — though there is
no reason to change a working vocabulary entry just to prove the point.

Check `is_available_mediaset_pc_sd` / `available_until` before playing, and treat
a brand with no available last episode as a miss rather than a failed turn.

### Blocker the report missed: this index must NOT go into `catalogCache`

`resolver/src/mergedSearch.ts:141-151` documents a load-bearing invariant —
**catalog membership *is* the claim that an RSS feed exists**:

> in-catalog → `tier1` (real feed); not-in-catalog → `tier3` (browser path)

Sounds-only brands have no feed by definition. Adding ~7k `/programmes` entries
to the same map flips every one of them from `tier3` to `tier1`;
`resolveTier1Rss` has no fallback, so the turn dies with `tier_exhausted`. This
is the same bug [[02-provider-routing-index-probe]] already had to fix once for
raw PIDs (the `[bmp]` passthrough widening).

Implementation constraints that follow:

- Either a **second map** or an explicit `has_feed` flag on `CatalogEntry`.
  `bestTokenMatch` / `catalogMatch` must search both; `toCandidate` must decide
  `source` from feed presence, not from membership.
- `CatalogEntry.feed_url` is currently required and `last_publish_date` drives
  the freshness tie-break. Exclusives have neither — **define the tie rule
  explicitly: a real podcast entry beats an exclusive on an equal score**, and a
  brand beats a series.
- `bestTokenMatch` and the phonetic pass are both full O(n) scans per query.
  1k → ~7k is a 7× cost inside the probe's 300 ms budget. Almost certainly still
  single-digit ms — **measure it, don't assume it**, and record the number.

### This shrinks the D6 hole; it does not close it

Caveat 4 above stands: `The News Quiz` and `The World at One` are not in the
player slice right now (seasonal). Those are two of the five titles that motivated
D6. So even with this index shipped, "no BBC match" means *probably* not on the
BBC, not *certainly*. **Flipping on the Spotify elimination default is therefore
a separate decision from landing this index**, and likely wants a second guard —
Spotify-side confidence from [[04-spotify-match-confidence]], or routing
no-match-on-either-side to the `PickFrom` dialogue in
[[05-resolution-verdict-and-confirm]] rather than defaulting.

## Related

- Gates: [[02-provider-routing-index-probe]]'s Spotify elimination default
- The directory this fills the gaps of: `archive/2026-07-07-catalog-from-podcast-directory`
- [[02-provider-routing-index-probe]] — the routing probe should search this index too

**2026-07-28 — task zero shipped: brands are playable now.** Landed as
`openspec/changes/brand-episode-play-resolution/` (resolver only; no orchestrator
change, no cross-service contract change).

The step turned out to be **two** requests rather than the one D12 predicted, and
the second one is what makes it good:

```
GET /programmes/<brand>/episodes/last.json  → broadcasts[0].programme.pid   (the child episode)
GET /programmes/<child>/playlist.json       → defaultAvailableVersion.pid   (the VPID)
```

`playlist.json` hands back exactly the VPID MediaSelector's `pc/cvid` shape
wants, so the brand path no longer touches Playwright **at all** — it goes
straight to Tier 2. D12 assumed the child PID would be fed back into the browser;
it doesn't need to be.

Verified against the resolver deployed on the dev VM (`make deploy-vm` first —
`make test-all` does not deploy, and an earlier session was burned by exactly
that):

| Brand | Before | After |
|---|---|---|
| PM `b006qskw` | failed | ✓ "Bordeaux wildfires just 9 miles…" |
| Today `b006qj9z` | failed | ✓ "27/07/2026" |
| The World This Weekend `b006qnz4` | 1 of 3 | ✓ "Transforming Saudi Arabia" |
| Take It From Here `b00cf9wv` | failed | ✓ "From 25/10/1955" |
| Waco `b08zxctj` | failed | ✓ "28/07/2017" |

**5/5, against 1/10 on the old `/sounds/brand/<pid>` route.** All returned UK HLS
stream URLs, and the resolved object keeps the *brand* `programme_id`, so nothing
downstream sees an episode PID it didn't ask for.

Latency, from inside the resolver container's `bbc` netns (the deployed path, not
the laptop): **179 ms** for the JSON route versus **2212 ms** for the browser
route on the same episode — 12× faster, and it needs neither a ready browser nor
a warm page. Three-run spread on the raw request pair was 240/318/459 ms cold.

Two things worth carrying forward into the index work:

- **`available_until: null` means "no expiry", not "unavailable"** (`b08zxctj`
  proves it). Rejecting on null would have dropped playable archive content. The
  authoritative unplayable signal is `defaultAvailableVersion: null` in
  `playlist.json`; `is_available_mediaset_pc_sd` is a cheap pre-filter that saves
  the second request.
- **Child PIDs are not all 8 characters** — `p002vsmz`'s child is
  `w1730nkr331w8yl`. Anything that regex-validates PID shape (as
  `mergedSearch.ts`'s `PID_RE` does) must not be pointed at these.

Every failure of the JSON path falls through to the browser exactly as before, so
the change is a strict improvement with no new failure mode. It does NOT retire
the `"the news"` → `p02nq0gn` workaround (D9): that entry is in `podcasts.json`,
so it resolves `source: 'tier1'` via RSS and never reaches this path — which is
just as well, since `p02nq0gn`'s own latest child reports
`is_available_mediaset_pc_sd: false` and would miss.

A critic pass caught one real defect before landing, worth recording because the
shape recurs: the new `resolver.tier3` span was emitted with the *right* stage,
outcome and count, but wrapped an empty callback — the JSON lookup was awaited
just outside it, so `dur_ms` read ~0 and the whole point of the span (making this
path's cost visible) was silently defeated. Span-shape assertions cannot catch
that; only a timing assertion can. There is now one, verified red against the old
placement.

---

**2026-07-28 — step 2 "size the win" measured. The answer is 4,349 net-new
entries, and four of the planned build rules change.**

Method: crawled all 27 letters of `/programmes/a-z/by/<letter>/player.json`
(523 requests, ~2 min, 120 ms spacing) and diffed against a live
`https://www.bbc.co.uk/podcasts.json` (1,004 entries). Both raw dumps kept so
the analysis is re-runnable without re-crawling.

```
A-Z player slice, all letters              15,251   (was 15,257 on 07-27 — churn)

  by ownership.service.type / programme.type
    radio/brand      4,619      tv/brand    1,850      null/episode  1,036
    radio/episode    3,834      tv/episode  1,770      null/brand      258
    radio/series     1,524      tv/series     298      null/series      61

  radio brand+series rows                   6,143
    − duplicate PIDs across letters           878   ← NEW, see rule 1
  unique radio brand+series                 5,265   (4,032 brand / 1,233 series)
    − already in podcasts.json by PID         860
  new by PID                                4,405
    − title already in podcasts.json           56   ← different PID, same show
  NET NEW                                   4,349   (4,294 distinct titles)
```

**So the index is a 5.3× expansion of the catalog, not the ~6× the raw 6,143
suggested.** D11's "~6–7k entries" estimate was 40% high — it counted rows, and
14% of the rows are duplicates.

The premise holds. All five titles this slice exists to supply are present as
brands and absent from `podcasts.json`:

```
Today                   brand b006qj9z  bbc_radio_four
PM                      brand b006qskw  bbc_radio_four
The World at One        brand b006qptc  bbc_radio_four
The World This Weekend  brand b006qnz4  bbc_radio_four
BBC News                brand p002vsmz  bbc_world_service
The News Quiz           ABSENT — still not in the player slice (D13 confirmed)
```

### Four rules for the build step

1. **Dedup by PID.** 878 of 6,143 radio brand/series rows are the *same PID*
   listed under more than one letter (`w13xttph`/`w13xttpk`/`w13xttpm` are three
   separate "Africa Eye" PIDs; other shows repeat one PID across letters).
   Un-deduped, the index is 14% redundant and the scorer sees exact-title ties
   that carry no information. Not previously noticed.

2. **Un-inversion is free — don't write the un-inverter.** Caveat 3 above says
   titles arrive inverted (`"Pact, The"`) and must be un-inverted before scoring.
   True of the *outer* `tleo_titles[].title`, which is the A–Z display string.
   The **nested `programme.title` is already correct** (`"The Pact"`). 1,713 radio
   rows differ between the two. Read the nested field and the whole problem
   disappears. This deletes a planned build step and its edge cases.

3. **Keep the `type === 'radio'` filter; the 285 unique null-ownership
   brands/series are not wanted.** Sampled: `BBC News at One`/`at Six`/`at Ten`,
   `BBC Scotland News`, `BBC Sport Africa`, `BBC Trailers`, `BBC英语教学`,
   `Belfast City Marathon` — TV bulletins, sport, trailers and foreign-language
   World Service output. Confirmed against `/programmes/<pid>.json` that the null
   is real in the source (`ownership.service.type: null`), not a crawl artefact.
   Recorded so nobody re-investigates whether the filter is dropping wanted rows.

4. **52 titles map to more than one PID inside the net-new set**, so the scorer
   will hit exact-title ties that PID-dedup does not resolve. Needs a documented
   tie-break — prefer `brand` over `series` (already decided at triage: "store the
   entry kind, so the scorer can prefer a brand over a series") and, below that,
   most recent `first_broadcast_date`. Cheap to add at build time; expensive to
   discover at play time, since a confident wrong match *plays*.

### One more reason the index must not join `catalogCache`

Already decided (membership *is* the claim that an RSS feed exists), but the
measurement adds an independent reason: **100 of the 1,004 `podcasts.json`
entries are absent from the player slice entirely.** The two sets are
complementary, not nested — the A–Z index cannot replace the directory even in
principle, and any design that merges them loses those 100.

### Playability, measured — and a cheap fix worth 30 points

The 4,349 figure counts entries the BBC's *player* slice says are available.
Whether they resolve through the shipped `episodes/last.json` → `playlist.json`
path is a different question, and it is the one that decides whether this index
helps or fills the catalog with confident-but-unplayable matches. Sampled 300 of
the 4,405 net-new-by-PID entries, spread deterministically across the whole
alphabetised set (a contiguous slice would be one letter and one commissioning
era), running the exact gates in `brandEpisode.ts`:

```
WIN                     196   65.3%      brand 122/215 (57%)
no_broadcasts            82              series  74/85  (87%)
not_available_pc_sd      21
expired                   1
```

**The dominant failure is not unavailability — it is that `episodes/last.json`
asks the wrong question.** It returns the last *broadcast*, and 82 of these
brands were never broadcast: podcast-native and online-only commissions
(`The Allusionist`, `A Bach Pilgrimage`) return `{"broadcasts":[]}` while having
perfectly playable episodes. `episodes/player.json` 404s for them.
**`GET /programmes/<pid>/children.json` does not** — it lists the children with
`is_available_mediaset_pc_sd` and `available_until` on each, the same two fields
the existing gate already uses, so it slots in without new logic.

Re-ran all 104 non-WIN entries through a `children.json` fallback:

```
attempted   104
RECOVERED    91          →  combined rate 287/300 = 95.7%
no_playable_child 13     ← genuinely nothing playable; correct to drop
```

**65.3% → 95.7% for one extra request on the miss path only.** Two consequences:

- **Step 3 is worth building.** At 65% the index would have been a third dead
  weight; at 96% it is close to what the player slice claims.
- **This is also a fix to the shipped play path**, not just to the index —
  `brandEpisode.ts` returns `null` for those 82-in-300 brands today and falls
  through to a 2.2 s browser search that may or may not work. Worth filing as a
  follow-on to `brand-episode-play-resolution` regardless of whether step 3 ever
  lands. Note it fails safe either way, so this is speed and hit-rate, not
  correctness.

**Ordering — the first pass got this wrong; corrected the same day after a
critic pass pushed back.** The claims originally written here (that document
order is the recency signal, and that `first_broadcast_date` / `actual_start` are
null on these children) were both extrapolated from a single brand and are false.
What is actually true, measured across the recovered set:

- **`children.json` is ordered reverse-alphabetically by title, not by recency.**
  `Pause For Thought` (3,516 children) runs "Zena Kazeme…" → "Virginia Luckett…";
  `Meridian` (2,416) runs "Zimbabwean music…" → "Women's literature";
  `The Archive Hour` (95) runs "I'm in Charge" → "Close to Home…". `Today`
  (`b006qj9z`) *looked* date-ordered only because its episode titles **are** dates
  ("14/08/2026", "19/06/2026") and sort reverse-alphabetically. The whole
  ordering story was an artifact of one brand's naming convention.
- **`actual_start` and `first_broadcast_date` are frequently populated** —
  `actual_start` on Pause For Thought / Meridian / AFC Bournemouth,
  `first_broadcast_date` on The Archive Hour.
- **`available_until` is nearly useless as the sort key here**: of the 91
  recovered brands, only **4** have a playable child carrying a parseable one.
  87 are dateless by that field, so the arbitrary document-order fallback — not
  the date sort — is what actually produced the measured 91/104.

So the shipped pick rule is: greatest of **`available_until` → `actual_start` →
`first_broadcast_date`** (each child resolves to one signal by that priority),
falling back to document order only when no playable child yields any parseable
signal — documented as arbitrary rather than as "newest".

**Pagination is a real, accepted limitation.** 20 of the 91 recovered brands have
more than one page, so the earlier justification ("brands with that many children
are broadcast brands that never reach here") is also false. `children.json`
supports no sort parameter — `order=` / `sort=` / `sortdirection=` are all
ignored, and `episodes/player.json` / `episodes/next.json` 404 — so there is no
cheap way to reach the newest child of a 71-page brand. Page 1 only stands
(71 requests on a play turn is not an option), which means for those ~20 brands
we return the best of an arbitrary alphabetical slice of 50: *a* playable
episode, not necessarily the newest one.

**Geo cross-check — done, the numbers are not an artefact of where they were
measured.** The crawl and the 300-sample ran from the laptop, which resolves as
**CH**, not GB. So 30 PIDs stratified across all three outcome classes (12 WIN,
10 no_broadcasts, 8 not_available_pc_sd) were re-run inside the resolver
container on the dev VM, through gluetun (`netns country: GB`): **30/30
agreement**. `/programmes` availability metadata describes UK availability
rather than varying by requester, so the sampling can be done from anywhere —
worth knowing, since it means the step-3 build can be prototyped off-VPN.

---

**2026-07-28 — the `children.json` fallback shipped** (commit `b2da8284`), as
task group 5 of `openspec/changes/brand-episode-play-resolution/`. This is the
"cheap fix worth 30 points" measured above, landed in the play path rather than
left as a note for the index build: `resolveBrandEpisodeVpid` now falls back to
`GET /programmes/<brand>/children.json` whenever `last.json` fails to name a
usable playable child, for every failure mode including a transport failure or
timeout.

Test evidence: 34 unit tests in `brandEpisode.test.ts` (each verified red first),
resolver suite 489 passed / 21 skipped, `make test-local` exit 0, typecheck
clean, `openspec validate --strict` passes. Verified against the LIVE API through
the real module, not a stub: `p0g9wbvb` The Allusionist → `p0jyg89z` "Singlish"
(129 ms), `p03bh1pc` A Bach Pilgrimage → `p03bh1rh` (65 ms), `b006qmtp` The
Archive Hour → `b00x2xd3` (59 ms) — all three previously missed — while `b006qskw`
PM and `b006qj9z` Today still win via `last.json` on today's episode.

A critic pass caught one real defect, worth recording because the shape is
subtle: `fetchProgrammesJson` *throws* on a transport failure or abort, and a
throw in the left operand of `??` skips the right operand entirely — so a hung
`last.json` made zero `children.json` attempts, contradicting the module's own
comment about falling back "for every way step 1 can fail". Fixed by catching
inside `resolveChildFromLastBroadcast`, with three tests pinning it (network
error, AbortError, and the deliberate asymmetry that a `playlist.json` throw
still collapses to `null`).

**Deferred, needs a human:** play one recovered brand end to end on the dev VM
("play the allusionist"). The module-level check above stops at the vpid; it does
not prove MediaSelector accepts it and audio comes out. Tracked as task 5.11 of
that change.

---

**2026-07-28 — step 3 started: the builder is in, as
`openspec/changes/sounds-programmes-index/`.** Task groups 1 and 2 of that change
landed; groups 3 (crawler + refresher) and 4 (merged-path wiring) are the next
two iterations.

What shipped: `resolver/src/catalog/programmesIndex.ts` — pure, no network —
turning A–Z `player.json` pages into a PID-keyed index of radio brands and
series. All four build rules from the sizing measurement are implemented and each
is pinned by a test that dies when the rule is deleted. 32 tests, resolver suite
521 passed / 21 skipped, `make test-local` exit 0.

**The tests run against two REAL captured pages**, not hand-written JSON:
`azPlayerLetterP.json` and `azPlayerLetterC.json`. The second one exists because
of a genuine hole the first-round implementer found and reported rather than
papering over: **letter `p` page 1 cannot pin the un-inversion rule at all.** Its
five inverted rows (`Pact, The`, `P Word, The`, …) are three radio *episodes* and
two *TV* brands, so every one is filtered out before a title is ever read — a
mutation reading the inverted outer title passed every real-data assertion.
Letter `c` page 1 carries five inverted rows that *are* radio brands/series, and
the mutation now fails on real data. The synthetic test is kept alongside, since
both captures are live endpoints that will drift.

The critic pass turned up one blocking finding, and it was a naming error of
mine: I had specified this as "a second Tier 1 index". In this system **Tier 1
names a playback path, not a lookup** — `source: "tier1"` means "played by
parsing its RSS feed" — and these entries have no feed. Anyone implementing
group 4 from that phrasing would naturally fold them into `tier1_count` and the
deterministic-clear short-circuit, whose contract is that the winner plays via
RSS, and the turn would fail on a feedless entry. Renamed throughout, and both
spec deltas now state the exclusion explicitly.

Three smaller findings also addressed:

- **The churn caveat is now in the spec, not just here.** The requirement says
  outright that the index reflects current availability and is not a membership
  oracle — a miss is evidence a title is not *currently available*, never proof
  it does not exist. That matters because [[02-provider-routing-index-probe]]'s
  elimination default is what will consult it.
- **Same-PID dedup is last-write-wins**, and is now pinned by a test with
  deliberately divergent payloads (the old test collapsed two byte-identical
  rows and so proved nothing about which won). `preferredOf` is deliberately not
  consulted there: one PID is one programme, so there is nothing to choose.
- **`series` entries get `/sounds/brand/<pid>` too.** Checked live rather than
  assumed: `m000j2tz`, `m000fp5h` and `p07snlvs` (all series) resolve through
  `resolveBrandEpisodeVpid` in 245–398 ms, because it works from the PID and
  never inspects the href. Emitting `/sounds/series/<pid>` would miss
  `BRAND_HREF_RE` and send the candidate to the browser instead.

### 2026-07-28 — step 3, group 3: the A–Z crawler and its refresher

`resolver/src/catalog/programmesCrawler.ts` (new, with 25 tests): the 27-letter
crawl over `a-z/by/<letter>/player.json?page=N`, the snapshot format, and
`ProgrammesIndexRefresher`. Nothing instantiates it yet — `src/index.ts` is
untouched on purpose, because where the index is consulted is group 4's
decision. Tasks 3.1–3.4 ticked; offline suite 521 → **546 passed / 0 skipped**;
`typecheck` and `openspec validate --strict` clean.

**Verified against the live endpoint, not just stubs**, because this is network
and timing code: `@` paginated through all 14 pages (416 rows) via
`encodeURIComponent`, `z` terminated on the real 404-past-the-last-page, `q`
went through `crawlAllLetters`; 171 entries built and the snapshot round-tripped
identically, 6.2 s. Two live facts the code is now built to rather than assuming:
**a page beyond the last returns HTTP 404 with an HTML body**, not an empty JSON
page, so a 404 on page > 1 is the normal end of a letter; and `@` is served both
raw and percent-encoded.

**The critic's one blocking finding was a copied constant.** The 60 s degraded
retry was lifted from `CatalogRefresher`, where its own comment justifies it for
a **single** request losing the startup race with the gluetun tunnel. Governing
a ~523-request crawl it meant that a crawl which completes but yields zero
usable entries — schema drift, or a sustained block — restarts back-to-back
forever, against the same egress IP the podcast-directory fetch and the Tier 3
browser search share, so a failure here could have degraded unrelated
capabilities. Replaced with 5 min → 1 h exponential backoff, reset on success,
with the 1-request-vs-523-request reasoning written next to the constant.
Measured by mutation: flattening it back to 60 s produces **181 full crawls in
three simulated hours against 8** with the backoff.

Also: the `total: 0` truncation hazard recorded in task 3.1 is handled (a page
claiming total 0 with rows is treated as unknown-length and paginated to
exhaustion, warned once per letter) and mutation-pinned; the production
`delayMs` default is now pinned by a test rather than left unverified because
every test overrode it; and four tests were found to be **passing for the wrong
reason** — `mockResolvedValue` hands out one `Response` whose body can only be
read once, so every crawl after the first was silently failing into the
soft-failure branch. That is precisely the failure mode that would have hidden
the backoff bug.

Deferred to group 4, now recorded as task 4.4 and marked a hard prerequisite of
4.1: the Quadlet single-file bind mount and `RADIOBOX_PROGRAMMES_SNAPSHOT_PATH`,
parallel to `catalog-snapshot.json`. Without them the container writes the
snapshot into its ephemeral overlay, it vanishes on restart, and every deploy
triggers a cold 523-request crawl.

### 2026-07-28 — step 3, task 4.4: deployment plumbing for the snapshot

The hard prerequisite recorded last iteration, done ahead of the merged-path
wiring so the wiring cannot be deployed into the trap. Four sites, mirroring
`catalog-snapshot.json` exactly: `RADIOBOX_PROGRAMMES_SNAPSHOT_PATH` in
`resolver.env.j2`, the seed + permissions pair in `env_rendering/tasks/main.yml`,
and the single-FILE bind mount in **both** `radiobox-resolver.container.j2` and
`deploy/satellite/quadlets/radiobox-resolver.container` — both, or the two
deployment paths diverge.

Checking `openspec/specs/` first turned up something the task hadn't
anticipated: `resolver-packaging` already carries an explicit requirement for
the *catalog* snapshot mount, so shipping a second mount with no matching
requirement would have left the capability under-described. Added as an ADDED
delta in the change, mirroring its structure and both scenarios.

**Verified by a real dev-VM deploy, not by reading the templates**, because this
change's failure mode is silent: without the seed, podman creates a *directory*
at the mount source and the in-container write fails at runtime. After
`make deploy-vm` (exit 0, 7/7 services healthy), on the VM
`/var/lib/radiobox/programmes-index-snapshot.json` exists 0-byte root:root 0640,
the env var renders to `/app/programmes-index-snapshot.json`, the `Volume=` line
is in the installed quadlet, and inside the container `stat` reports **"regular
empty file"** and it is writable. The empty seed is deliberate: it fails JSON
parse, so `warm()` reports `source: empty` rather than a fake 0-entry snapshot.

Two things the implementer had inferred rather than checked, now checked:
`resolver/Containerfile` really is `WORKDIR /app`, and the env var / host path /
container path are spelled identically at all six sites including
`programmesCrawler.ts`. `ansible-playbook --syntax-check` exit 0.

Still open in group 4: 4.1–4.3, the merged-path lookup leg itself.

### 2026-07-28 — step 3, tasks 4.1–4.3: the merged-path lookup leg

The index is now consulted. `mergedSearch.ts` gains `setProgrammesIndex`, a
`programmesIndexSearch` leg contributing at most one token match plus one
phonetic assist, a `programmesIndexCount`, and a three-way `mergeAndDedupe`;
`index.ts` warms and starts the refresher. Candidates carry `source: "tier3"`
with `/sounds/brand/<pid>` for both kinds, are excluded from `tier1_count` and
from the short-circuit, and never enter `catalogCache`. Offline suite 546 →
**563 passed / 0 skipped**.

**The 40-page crawl cap was truncating the catalogue, and only a full live crawl
found it.** The cap was mine, fitted to the largest letter I had sampled
(`c`, 874 rows → 30 pages). Letters `s` and `t` are both over 1,200 rows, so
they were being cut short on every crawl — the built index came out at 5,059
entries and `Today` was missing entirely. Raised to a genuine runaway backstop
of 200 (the real terminator is `offset + returned >= total`), and the re-crawl
gives **523 pages / 5,265 entries with no truncation warnings** — exactly the
figure step 2's sizing measured, which is the strongest evidence the two
measurements now agree. The truncation warning also names the letter's reported
total, so a recurrence is diagnosable from one log line. No unit test could have
caught this: it needed all 27 letters against the live endpoint.

**`The World at One` was never actually missing.** The 2026-07-27 note recording
it as absent was wrong — it is present as `World at One` (`b006qptc`); the probe
compared exact title strings, and the index carries canonical `/programmes`
titles, which often drop a leading article. Corrected in the spec delta, with
the lesson stated where it matters: an elimination decision consulting this
index must match titles the way the resolver's scorer does, not by string
equality. `The News Quiz` IS genuinely absent (0 of 5,265), so the churn caveat
stands on a verified example instead of a half-wrong pair.

Two design holes caught in review:

- **An RSS-promoted browser candidate could be silently demoted.** If
  `probeBrandRssFeeds` promoted a browser candidate to `source: "tier1"`, the
  index's feedless duplicate of the same PID would win the PID dedupe and undo
  the promotion — a regression against shipped behaviour. Now filtered on the
  RSS-playable PID set, pinned by a test. (Found by the implementer against my
  brief, which had reasoned only about directory-vs-index.)
- **The leg ran on the short-circuit fast path and threw the result away** — two
  linear scans over 5,265 entries, one running Levenshtein per entry, on the one
  path the short-circuit exists to make fast. Moved below the early return, and
  the test counts map scans rather than trusting the resulting count, which a
  discarded-work implementation would also satisfy.

Latency at the real corpus, measured rather than assumed: 3.1–9.5 ms typical,
19.1 ms worst case (a query matching nothing, where no early-out fires).
Determinism is stronger than task 4.3 asked for: a total order (kind, recency,
then PID) rather than reliance on `preferredOf`'s stability plus a caller
iteration order we do not control, so the winner cannot flap with crawl order.

Deferred, and recorded as tasks rather than omitted: 4.6 index candidates are
not RSS-probed; **4.7 `catalogMatch()` still reads `catalogCache` only** — the
probe [[02-provider-routing-index-probe]] calls — because widening it changes
what a hit MEANS (from "RSS-playable" to "the BBC currently lists this"), and
that is 02's decision to make.

### 2026-07-28 — step 3 close-out: verified running on the dev VM

The four commits (`b843a98f` builder, `1a39159d` crawler/refresher, `41160bf0`
deploy plumbing, `bf33f453` merged-path leg) had each been verified in isolation.
This deployed them together and watched the whole lifecycle on a real service:

- **Virgin start is honest and non-blocking.** The seeded-empty snapshot fails to
  parse, so `warm()` reports `programmes index loaded: 0 entries (source: empty)`
  — not a fake 0-entry snapshot — and the podcast catalog loaded in the *same
  millisecond*, confirming the 523-request crawl is genuinely off the startup
  path.
- **The background crawl completes:** `programmes index background crawl
  complete: 5265 entries`, 200 s after start, with **zero truncation warnings**.
  5,265 is the same figure the step-2 sizing measured independently and the same
  the laptop crawl produced after the page-cap fix — three separate measurements
  now agree.
- **The snapshot persists through the single-FILE bind mount**: 1,008,602 bytes
  written to `/var/lib/radiobox/programmes-index-snapshot.json`.
- **A restart warms from it instantly**: `programmes index loaded: 5265 entries
  (source: snapshot)`. That is the `resolver-packaging` delta's first scenario
  demonstrated on a real deployment rather than argued from the code, and it is
  the whole point of task 4.4 — without the mount this line would have read
  `0 entries (source: empty)` and triggered a cold re-crawl on every restart.

**Outstanding human check (why this is `ready-for-human`, not `done`):** play an
index-only title end to end and confirm audio — "play the world at one" is the
natural one, since it is present in the index (`World at One`, `b006qptc`) and
absent from `podcasts.json`, so it exercises the new leg specifically. I did not
do this myself: the merged path is only reachable through `/play`, which emits
audio, and that is not something to trigger unprompted. This mirrors the
outstanding check on `brand-episode-play-resolution` task 5.11 and is the same
shape of gap: every layer below playback is verified, the last inch needs ears.

The change should not be archived until that check passes.

### 2026-07-28 — human check PASSED, and a new bug found doing it

Spoken to the dev VM by the user, with me watching the traces.

**The check that passed: "play the autism curve."** `The Autism Curve`
(`m002bswl`) is a Radio 4 brand present in the programmes index and absent from
`podcasts.json`, chosen after pre-verifying it resolves to a playable episode
(296 ms) so a voice attempt wouldn't be wasted:

```
merged audio search   rank_path_pre=merged  tier1_count=1  tier3_count=23
                      programmes_index_count=1  merged_count=23
on-demand ranked      deterministic_clear  chosen=m002bswl score=1.0
resolver.tier3        outcome=win  vpid_source="programmes_json"
resolver.mpv.first_playing  ok  dur_ms=4120
```

The leg contributed a candidate, the winner resolved through the `/programmes`
brand→episode JSON path rather than browser VPID extraction, and audio started
in 4.1 s. "Stop playing" was handled cleanly after.

**Attribution caveat, stated rather than glossed:** the browser search also
returned 23 candidates and `merged_count` shows two were deduped, so this title
was almost certainly found by both legs. Index candidates are inserted ahead of
browser ones, so the surviving candidate is the index's — but this proves the
leg *works* end to end, not that it *rescued* a turn the browser would have
lost. Demonstrating rescue needs a title the browser search cannot find, which
is a harder test to construct and is not what this check was for.

**The bug found on the way: the first attempt never reached the resolver.**
"play the world at one" was answered with "playing BBC World Service" — the
scoped intent extraction chose `kind: live_radio`, and the resolver logged
`skip_reason: "live_radio"` on both tier1 and tier3, exactly as it should for
that input. Filed as [[11-bbc-intent-live-radio-misfire]]. It is a *kind* error
upstream of everything this issue built, it is a general case rather than a
one-off (`The World at One`, `The World This Weekend`, `The News Quiz`,
`Radio 4 Appeal` all contain station words), and the verdict/confirm work in
[[03-never-blind-play]] cannot catch it, because a live-radio turn never
produces on-demand candidates to be uncertain about.

Also worth recording from that trace: `orch.catalog_probe` scored **0.667,
below_threshold**, because it reads `catalogCache` only. Against the programmes
index the same query hits `World at One` (`b006qptc`) strongly. That is task
4.7's deferral showing up in the wild on the very first real query — evidence
for [[02-provider-routing-index-probe]] when it decides what a probe hit means.

This closes issue 07. `openspec/changes/sounds-programmes-index/` is ready to
archive.
