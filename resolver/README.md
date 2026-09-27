# resolver

BBC Sounds browser-control service for Radiobox. Runs on the Linux VM, drives Playwright against a host-provided Chromium binary, and exposes an HTTP API the Rust orchestrator calls.

## Runtime notes

- Browser binary comes from `CHROMIUM_BINARY` when set; otherwise resolver falls back to `/usr/bin/chromium`.
- Current canonical host path is `/usr/bin/chromium` on the Lima-managed Debian arm64 guest.
- Browser launches with `headless: false` and is expected to run under the VM's display wrapper (for example `xvfb-run` via systemd).
- If the Chromium CDP connection drops (or a request hits a fatal browser error), resolver relaunches the browser session in-process (`scheduleBrowserRecovery` in `src/browser.ts`), retrying until it reconnects; the process itself keeps running. `/health` / `/status` report the browser state meanwhile.

## HTTP endpoints

Routes are registered in `src/index.ts` (directly or via the `register*Route(s)` modules).

### Playback (mpv; `src/playRoute.ts`)

- `POST /play` — resolve a query/content ref and start playback in mpv.
- `POST /play/chosen` — start playback of a previously offered candidate.
- `POST /pause`, `POST /unpause`, `POST /stop` — control the current mpv playback.
- `GET /state` — current playback state without changing anything.
- `POST /seek` — seek within on-demand playback (`src/seekRoute.ts`).
- `POST /volume/duck`, `POST /volume/restore`, `POST /volume/host` — volume control (`src/volumeRoutes.ts`).
- `GET|POST /output/zone`, `POST /spotify/event` — output-zone selection and Spotify hand-off events (`src/zoneRoutes.ts`).
- `GET /schedules/:station_pid/:date` — proxy to BBC's schedule JSON (UK-gated).

Response shapes are pinned by the generated fixtures under `contracts/resolver/` — treat those, not this README, as the source of truth.

### Browser control (`src/browserRoutes.ts`)

- `POST /navigate`, `POST /snapshot`, `POST /action`, `POST /search`, `POST /evaluate` — drive the Chromium page via the accessibility tree.

### Other

- `GET /catalog/match`, `GET /programmes/:programme_id/episodes` (`src/catalogMatchRoute.ts`, `src/programmesRoute.ts`), `GET /live-shim/:stationId.m3u8` (`src/liveShimRoute.ts`), `POST /login`, `GET /health`, `GET /status`.

### Content Resolution

- `GET /resolve/on-demand?query=<query>` — Resolve an on-demand programme via browser-assisted search. Returns metadata required for media resolution.

Response shape:

```json
{
  "title": "Desert Island Discs",
  "id": "m0028y0m",
  "vpid": "m0028y0m",
  "url": "https://www.bbc.co.uk/sounds/play/m0028y0m"
}
```

Error responses:

- `404 No matching programme found for query: <query>` — search yielded no results.
- `502 <error message>` — infrastructure or browser failure.

Note: Requires VPN readiness to access BBC Sounds search results.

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
- `/snapshot` and `/evaluate` are debug-only: registered only when `RADIOBOX_RESOLVER_DEBUG_ROUTES=1` (on for the dev/CI VMs, off on the Pi); otherwise 404.
- `POST /login` — trigger BBC ID login using `BBC_ID_EMAIL` / `BBC_ID_PASSWORD`.
- `POST /seek` — seek the live/on-demand stream:
  - `{ "position_s": N }` — absolute seek (on-demand restart).
  - `{ "position_s": N, "mode": "relative_back_from_live" }` — rewind N seconds into BBC's broadcast history. If mpv is on the master live URL, the resolver swaps to the local `/live-shim/<station>.m3u8` URL and seeks. If already on the shim, it's a pure IPC seek.
  - `{ "mode": "live_edge" }` — return to live edge. If mpv is on the shim, swaps back to the master URL. If already on master, no-op (`swapped: false`).

### Live-radio rewind shim (loopback only)

`GET /live-shim/:stationId.m3u8` — loopback-only endpoint that transforms BBC's `.rewind.m3u8` variant (a 6-hour rolling window of live radio) into a VOD-shaped manifest mpv can deep-seek through. Used by the `/seek` URL-swap modes above. See [`openspec/specs/live-radio/spec.md`](../openspec/specs/live-radio/spec.md) for the two-mode model (live play uses BBC's master URL; rewind swaps to the shim).

## Environment variables

The service loads `.env` automatically via `dotenv`.

| Variable | Default | Required | Purpose |
|---|---|---|---|
| `PORT` | `3000` | No | HTTP listen port. |
| `HOST` | `0.0.0.0` | No | HTTP bind host. |
| `CDP_PORT` | `9222` | No | Chromium remote debugging port exposed by the VM browser process. |
| `CHROMIUM_BINARY` | `/usr/bin/chromium` | No | Override the Chromium executable path used by Playwright. Leave unset on the canonical Debian/Lima path unless you need a non-default Chromium binary. |
| `NORDVPN_ACCESS_TOKEN` | _(unset)_ | For automated VPN login | Token used by the Ansible-rendered guest environment to log NordVPN into a headless Linux guest before `nordvpn connect`. Add a real token before the first live bootstrap/deploy run that needs VPN automation. |
| `NORDVPN_CONNECT_GROUP` | `uk` | No | NordVPN target used by deploy/setup automation when bringing the guest VPN up. |
| `STORAGE_STATE_PATH` | `/app/bbc-storage-state.json` | No | Path to persisted Playwright storage state used for BBC login session restore. |
| `RADIOBOX_CATALOG_SNAPSHOT_PATH` | `<cwd>/catalog-snapshot.json` | No | Path where the last good podcast-directory fetch is persisted (deploy sets `/app/catalog-snapshot.json`, bind-mounted from `/var/lib/radiobox/catalog-snapshot.json` so it survives container restarts). Loaded at startup when the directory fetch fails. |
| `RADIOBOX_PODCAST_DIRECTORY_URL` | `https://www.bbc.co.uk/podcasts.json` | No | Source of the Tier 1 podcast catalog (~1,000 brands). Override to a dead endpoint to exercise the snapshot/empty failure ladder. |
| `BBC_ID_EMAIL` | _(unset)_ | Only for login flows | BBC account email used by `POST /login` and automatic login-redirect recovery. |
| `BBC_ID_PASSWORD` | _(unset)_ | Only for login flows | BBC account password used by `POST /login` and automatic login-redirect recovery. |
| `RADIOBOX_PLAYBACK_STALL_MS` | `6000` | No | Wall-clock milliseconds the live-radio playback watchdog waits without `playback-time` advancing before it kills mpv and respawns it on the same URL. Set to `0` to disable the watchdog (legacy behaviour, useful as an opt-out if it misbehaves in the field). |
| `RADIOBOX_LIVE_SHIM_REOPEN_S` | `45` | No | Seconds-before-EOF threshold at which the resolver auto-swaps mpv from the rewind shim back to BBC's master live URL (the "rewound listener caught up to live" case — see live-radio-rewind-via-manifest-shim D9). |

Notes:

- `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` are required only when calling `/login` or when auto-recovering from a BBC login redirect.
- If credentials are unset, auth state remains unauthenticated and protected content flows may fail until login is completed.
- The playback watchdog is rate-limited to one respawn per 30 seconds per `ContentRef.url`. A second stall on the same URL inside that window transitions `/state` to `error` with `error.message` containing `"playback_stalled_repeatedly"` rather than spawning a third mpv. Every respawn (and every repeat-stall failure) emits a `resolver.mpv.respawn` span on the structured log stream.

## Development

```
npm install
npm run dev          # watch mode
npm run test:unit    # unit tests (no browser, no network)
npm run build
```

Route-contract coverage for `GET /resolve/on-demand` lives in unit tests with mocked browser/resolver dependencies, so it runs without a VM, browser, or VPN.

Live resolver integration is opt-in and requires a running resolver plus BBC-accessible browser environment:

```bash
RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://<vm-ip>:3000 npx vitest run tests/integration/resolver.integration.test.ts
```

## Deploying to the VM

The service runs on the Linux VM under systemd via the `radiobox-resolver.service` Quadlet generated from the canonical Ansible templates.

For the laptop-managed Lima path, the deploy workflow is:

```bash
PYTHONPATH=. python3 deploy/vm/bootstrap_lima_vm.py
ansible-playbook deploy/ansible/bootstrap.yml --limit laptop_vms
ansible-playbook deploy/ansible/verify.yml --limit laptop_vms
```

For subsequent resolver updates from `resolver/` you can still use:

```bash
npm run deploy
```

That now invokes `ansible-playbook deploy/ansible/update.yml` instead of the legacy shell deploy helper.

Deployment secrets and per-host overrides live under `deploy/ansible/inventory/`; see [deploy/satellite/README.md](../deploy/satellite/README.md) for the canonical control-plane details.

### One-time BBC ID login (per VM, persists across restarts)

```bash
curl -sS -X POST "$RESOLVER_URL/login"
```

This persists `bbc-storage-state.json` on the VM; subsequent deploys keep the
session via the mounted `/var/lib/radiobox/bbc-storage-state.json` volume.

## Testing against the deployed VM

Integration tests run against a live resolver instance — they require UK VPN up
and `RESOLVER_URL` pointing at the VM or an SSH tunnel.

```bash
# Full integration suite against a live deployed target
RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://127.0.0.1:13000 npm run test:integration:live

# Against a locally-running dev instance (npm run dev)
npm run test:local
```

`npm run test:integration` picks up `RESOLVER_URL` from `.env` via `dotenv`. The
integration source is in [tests/integration/bbc-sounds.integration.test.ts](tests/integration/bbc-sounds.integration.test.ts).

For CDP-level browser debugging against the deployed VM, tunnel Chrome DevTools to
localhost and connect Playwright to `http://127.0.0.1:9222`:

```bash
ssh -L 9222:127.0.0.1:9222 "$VM_USER@$VM_HOST"
```
