# vm-service

BBC Sounds browser-control service for Radiobox. Runs on the Linux VM, drives Playwright against Debian system Chromium (`/usr/bin/chromium`), and exposes an HTTP API the Rust orchestrator calls.

## Runtime notes

- Browser binary is fixed to `/usr/bin/chromium` (Debian package), not Playwright's bundled Chromium.
- Browser launches with `headless: false` and is expected to run under the VM's display wrapper (for example `xvfb-run` via systemd).
- If the browser disconnects, vm-service exits and relies on systemd to restart the whole service (no in-process relaunch).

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

### Health (infrastructure readiness)

- `GET /health` — VPN + browser process readiness. Used by the orchestrator to gate Tier 2/3 delegation.

Response shape:

```json
{
  "vpn": {
    "connected": true,
    "detected_country": "GB",
    "last_check": "2026-04-19T10:30:00Z"
  },
  "browser": { "running": true }
}
```

On VPN check failure/timeout the shape degrades cleanly (still 200):

```json
{
  "vpn": { "connected": false, "detected_country": null, "last_check": "...", "reason": "check_timeout" },
  "browser": { "running": true }
}
```

On browser crash:

```json
{
  "vpn": { "connected": true, ... },
  "browser": { "running": false, "reason": "Browser process disconnected unexpectedly" }
}
```

Notes:
- VPN status is cached for up to 10 seconds; `nordvpn status` shells out with a 5-second timeout.
- `/health` always returns 200 — the payload carries the state; only transport/internal failures yield non-2xx.

### Status (application state)

- `GET /status` — session, current page, playback state. Returns 503 if the browser is unavailable.

Response shape:

```json
{
  "session": { "authenticated": true, "email": "user@example.com" },
  "page": { "url": "https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm", "title": "Radio 4 - Listen Live - BBC Sounds" },
  "playback": { "state": "playing", "mediaTime": 12.3, "duration": null, "source": "blob:https://www.bbc.co.uk/..." }
}
```

If the playback probe throws, `playback` is `{ "state": "error", "error": "..." }` rather than silently reporting idle.

### Other endpoints

- `POST /navigate` — `{ url }` → navigate the browser.
- `POST /snapshot` — `{ selector? }` → ARIA snapshot (YAML).
- `POST /action` — `{ role, name }` → click by a11y role and name. For **non-playback** interactions only (e.g., clicking a search-result card).
- `POST /search` — `{ query }` → navigate to BBC Sounds search and return a results snapshot.
- `POST /evaluate` — `{ script }` → run JS in the page context (debugging).
- `POST /login` — trigger BBC ID login using `BBC_ID_EMAIL` / `BBC_ID_PASSWORD`.

## Environment variables

The service loads `.env` automatically via `dotenv`.

| Variable | Default | Required | Purpose |
|---|---|---|---|
| `PORT` | `3000` | No | HTTP listen port. |
| `HOST` | `0.0.0.0` | No | HTTP bind host. |
| `CDP_PORT` | `9222` | No | Chromium remote debugging port exposed by the VM browser process. |
| `STORAGE_STATE_PATH` | `bbc-storage-state.json` | No | Path to persisted Playwright storage state used for BBC login session restore. |
| `BBC_ID_EMAIL` | _(unset)_ | Only for login flows | BBC account email used by `POST /login` and automatic login-redirect recovery. |
| `BBC_ID_PASSWORD` | _(unset)_ | Only for login flows | BBC account password used by `POST /login` and automatic login-redirect recovery. |

Notes:

- `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` are required only when calling `/login` or when auto-recovering from a BBC login redirect.
- If credentials are unset, auth state remains unauthenticated and protected content flows may fail until login is completed.

## Development

```
npm install
npm run dev          # watch mode
npm run test:unit    # unit tests (no browser, no network)
npm run build
```

Integration tests require a running VM with UK VPN active and `VM_SERVICE_URL` set — see [tests/integration/bbc-sounds.integration.test.ts](tests/integration/bbc-sounds.integration.test.ts).

Useful commands:

```bash
npm run test:integration
npm run test:local
```
