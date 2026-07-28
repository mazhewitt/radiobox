# Resolver Unit Test Fixtures

Two families of captured fixture live here: Playwright ARIA snapshots of the BBC
Sounds search results page, and JSON captures of BBC HTTP endpoints. Both let
resolver unit tests run with no browser and no network.

# Search ARIA Snapshot Fixtures

These YAML files are Playwright `ariaSnapshot()` captures from the BBC Sounds search results page.
They are used by resolver unit tests to exercise candidate extraction without a live browser.

## Provenance

| File | Query | BBC Search URL | Captured |
|------|-------|----------------|---------|
| `search-PM.yaml` | `PM` | `https://www.bbc.co.uk/sounds/search?q=PM` | 2026-05-05 (live UTM resolver, UK VPN) |
| `search-food-programme.yaml` | `food programme` | `https://www.bbc.co.uk/sounds/search?q=food+programme` | 2026-05-05 (live UTM resolver, UK VPN) |
| `search-today.yaml` | `today` | `https://www.bbc.co.uk/sounds/search?q=today` | 2026-05-05 (live UTM resolver, UK VPN) |
| `search-the-archers.yaml` | `the archers` | `https://www.bbc.co.uk/sounds/search?q=the+archers` | 2026-05-05 (live UTM resolver, UK VPN) |
| `search-desert-island-discs.yaml` | `desert island discs` | `https://www.bbc.co.uk/sounds/search?q=desert+island+discs` | 2026-05-05 (live UTM resolver, UK VPN) |

## Recapturing

With the dev VM running and UK VPN active, use the resolver's `POST /search` endpoint:

```bash
curl -s -X POST http://localhost:4200/search \
  -H 'Content-Type: application/json' \
  -d '{"query":"PM"}' | jq -r .snapshot > resolver/tests/unit/fixtures/search-PM.yaml
```

Repeat for each query. After recapture, update the "Captured" date in this table
and verify that `npm test` still passes (if results diverge, update the expected
candidate sets in `resolver.test.ts`).

## Format

Playwright's `ariaSnapshot()` produces YAML describing the accessibility tree.
Links matching `/sounds/play/`, `/sounds/series/`, or `/sounds/brand/` are extracted
as candidates. Non-audio results (missing those path patterns) are dropped, as are
live-station hrefs (`/sounds/play/live/...`).

Current Playwright versions emit links in a block form:

```yaml
- link "Title, Description":
  - /url: /sounds/brand/<id>
  - text: Title
```

Older versions used an inline form (`- link "Title" [href="/sounds/..."]`); the
parser handles both for back-compat with the synthetic snippets used in unit tests.

# /programmes A–Z Player Slice Fixtures

JSON captures of the BBC `/programmes` A–Z **player** slice, the source for the
second Tier 1 index built by `src/catalog/programmesIndex.ts`. The endpoint is
public, unauthenticated and machine readable — 30 entries per page, 27 letters
(`a`–`z` plus `@`).

## Provenance

| File | Letter / page | Capture URL | Captured |
|------|---------------|-------------|---------|
| `azPlayerLetterP.json` | `p`, page 1 | `https://www.bbc.co.uk/programmes/a-z/by/p/player.json?page=1` | 2026-07-28 (live) |
| `azPlayerLetterC.json` | `c`, page 1 | `https://www.bbc.co.uk/programmes/a-z/by/c/player.json?page=1` | 2026-07-28 (live) |

Two letters are captured deliberately, not redundantly — see "Which capture pins
what" below.

## Recapturing

```bash
curl -sL 'https://www.bbc.co.uk/programmes/a-z/by/p/player.json?page=1' \
  -o resolver/tests/unit/fixtures/azPlayerLetterP.json
curl -sL 'https://www.bbc.co.uk/programmes/a-z/by/c/player.json?page=1' \
  -o resolver/tests/unit/fixtures/azPlayerLetterC.json
```

## Composition of `azPlayerLetterP.json`

`programmesIndex.test.ts` asserts against this breakdown, so a recapture will
almost certainly need those expectations updated. As captured, `atoz.total` is
643, `limit` 30, `page` 1, `offset` 0, and the 30 rows are:

| `ownership.service.type` / `programme.type` | Rows | In the index? |
|---|---|---|
| radio / brand | 7 | yes |
| radio / series | 1 | yes |
| radio / episode | 7 | no — bare episodes are excluded |
| tv / brand | 8 | no |
| tv / series | 4 | no |
| tv / episode | 3 | no |

So exactly 8 of the 30 survive. Five rows carry an inverted outer display title
whose nested `programme.title` differs (`P Word, The`/`The P Word`, `Pact,
The`/`The Pact`, `Pain of Emotion, The`/`The Pain of Emotion`, `Pale Horse,
The`/`The Pale Horse`, `Panama Papers, The`/`The Panama Papers`) — note that
none of these five is a radio brand or series (three are bare radio episodes,
two are television brands), so none survives the filter and none ever reaches
the title assignment. **This capture therefore cannot pin the "title comes from
the nested programme" rule.** The `c` capture below is the one that does.

## Composition of `azPlayerLetterC.json`

As captured, `atoz.total` is 874, `limit` 30, `page` 1, `offset` 0, and the 30
rows are:

| `ownership.service.type` / `programme.type` | Rows | In the index? |
|---|---|---|
| radio / brand | 8 | yes |
| radio / series | 4 | yes |
| radio / episode | 5 | no — bare episodes are excluded |
| tv / brand | 6 | no |
| tv / episode | 5 | no |
| *(null)* / brand | 1 | no — `ownership.service.type` is literally `null` |
| *(null)* / episode | 1 | no — same |

So exactly 12 of the 30 survive, and 18 do not. There is no tv/series row on
this page.

Unlike the `p` capture, this one carries **five inverted rows that ARE radio
brands or series**, so they survive the filter and their titles are read:

| PID | `programme.type` | Outer (inverted) | Nested (indexed) |
|---|---|---|---|
| `p03cgmw5` | brand | `Calendar, The` | `The Calendar` |
| `m000fp5h` | series | `Californian Century, The` | `The Californian Century` |
| `p07snlvs` | series | `Call of the Wild by Jack London, The` | `The Call of the Wild by Jack London` |
| `b09gnnn6` | brand | `Call to Art, A` | `A Call to Art` |
| `m000kxjp` | brand | `Call Up, The` | `The Call Up` |

Note `Call to Art, A`: the inversion is not always `, The`, so a check narrowed
to `/, The$/` is too weak.

## Which capture pins what

- **`c` pins the nested-title rule on real data.** Mutating the builder to read
  the outer `tleo_titles[].title` fails three real-data assertions in
  `programmesIndex.test.ts` (the letter-c un-inversion test, the field-mapping
  test for `b09gnnn6`, and the two-page union test). Before this capture existed,
  that mutation was caught only by a synthetic page.
- **`c` also pins the null-ownership drop on real data** (`w13xttqt`,
  `p07t5mp9`), which was likewise synthetic-only before.
- **`p` is kept** because it is the capture the original sizing measurement was
  taken against, it has a different type mix (it contains tv/series rows, which
  `c` does not, and a real `first_broadcast_date: null` on a surviving radio
  brand), and the two together give the crawler-shaped multi-page test its
  8 + 12 = 20 expectation.
- **The synthetic rule-2 and rule-3 pages in the test file are kept too.** Both
  captures come from a live endpoint that will drift on recapture; the synthetic
  pages isolate the rules from that churn, and the synthetic rule-3 page also
  covers the absent-`ownership` and null-`service` variants that neither capture
  happens to contain.

To re-derive either breakdown after a recapture (swap the letter in the path):

```bash
node -e '
const a = JSON.parse(require("fs").readFileSync("resolver/tests/unit/fixtures/azPlayerLetterP.json","utf8")).atoz;
const c = {};
for (const t of a.tleo_titles) {
  const p = t.programme || {};
  const s = p.ownership && p.ownership.service ? p.ownership.service.type : "(none)";
  c[s + "/" + p.type] = (c[s + "/" + p.type] || 0) + 1;
}
console.log(a.total, a.limit, a.page, a.offset, c);
'
```

To list the rows where the outer and nested titles disagree:

```bash
node -e '
const a = JSON.parse(require("fs").readFileSync("resolver/tests/unit/fixtures/azPlayerLetterC.json","utf8")).atoz;
for (const t of a.tleo_titles) {
  const p = t.programme || {};
  if (t.title !== p.title) console.log(p.type, p.pid, JSON.stringify(t.title), "->", JSON.stringify(p.title));
}
'
```
