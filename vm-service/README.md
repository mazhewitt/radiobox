# vm-service

BBC Sounds browser-control service for Radiobox. Runs on the Linux VM, drives a headless Chromium via Playwright, exposes an HTTP API the Rust orchestrator calls.

## HTTP endpoints

### Playback (preferred for media control)

- `POST /playback/play` — start playback on the loaded BBC Sounds page. Returns the canonical playback-state object.
- `POST /playback/pause` — pause playback. Returns the canonical playback-state object.
- `POST /playback/stop` — stop playback (pause + seek to 0 on on-demand; pause alone on live). Returns the canonical playback-state object.
- `GET /playback/state` — return the canonical playback-state object without changing anything.

The canonical playback-state object:

```json
{
  "state": "playing",           // one of: playing, paused, stopped, loading, error, idle
  "mediaTime": 12.3,            // seconds, optional
  "duration": 1800,             // seconds, null for live, optional
  "source": "https://...m3u8",  // currentSrc, optional
  "error": { "code": 4, "message": "DECODE_ERR" } // only when state === "error"
}
```

Error responses:

- `404 playback control not found for verb: <play|pause|stop>` — the page has a media element but no matching accessible button.
- `409 no media element present on the current page` — no `<audio>`/`<video>` anywhere (including shadow DOM). Navigate to a BBC Sounds play page first.

Callers MUST use `/playback/*` for media control — do not drive playback by posting to `/action` with BBC play/pause labels.

### Other endpoints

- `POST /navigate` — `{ url }` → navigate the browser.
- `POST /snapshot` — `{ selector? }` → ARIA snapshot (YAML).
- `POST /action` — `{ role, name }` → click by a11y role and name. For **non-playback** interactions only (e.g., clicking a search-result card).
- `POST /search` — `{ query }` → navigate to BBC Sounds search and return a results snapshot.
- `POST /evaluate` — `{ script }` → run JS in the page context (debugging).
- `POST /login` — trigger BBC ID login using `BBC_ID_EMAIL` / `BBC_ID_PASSWORD`.
- `GET /status` — service + browser + auth + VPN + playback health. The `playback` field on `/status` is the same canonical shape returned by `/playback/state`.

## Development

```
npm install
npm run dev          # watch mode
npm run test:unit    # unit tests (no browser, no network)
npm run build
```

Integration tests require a running VM with UK VPN active and `VM_SERVICE_URL` set — see [tests/integration/bbc-sounds.integration.test.ts](tests/integration/bbc-sounds.integration.test.ts).
