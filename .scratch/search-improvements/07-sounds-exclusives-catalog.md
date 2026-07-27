# Adjacent: catalog the most popular Sounds-only exclusives

Status: ready-for-agent (triaged 2026-07-27) — **the gate on stage 1's Spotify
default**. All three original open questions are now closed: the data source is
the BBC `/programmes` A–Z JSON index (D8), the slice and the refresh cadence were
decided at triage (see the "triaged" comment below). The "wait two weeks for T3
logs" plan is superseded — the index is enumerable, so there is no tail to
measure first.

**Task zero is DONE (2026-07-28)** — play-time brand→episode resolution shipped
as `openspec/changes/brand-episode-play-resolution/`, verified on the dev VM:
the five brands that previously failed (PM, Today, TWTW, Take It From Here, Waco)
now resolve 5/5, against 1/10 before. The next step is step 2 below — sizing the
A–Z difference against `podcasts.json` — and then the index build itself.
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
2. **Size the win.** Of the ~11k radio-owned A–Z entries, how many are NOT already
   in `podcasts.json`? That difference, not the raw 15,257, is what this index
   adds.
3. **Then build**, per the slice decided at triage (radio brands + series, bare
   episodes dropped, titles un-inverted) — and keep it OUT of `catalogCache`,
   whose membership is itself the claim that an RSS feed exists.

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
