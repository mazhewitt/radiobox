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
