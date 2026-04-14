## Context

Phase 1 established a UTM Debian ARM VM with WireGuard VPN and Chromium — BBC Sounds plays live radio in the VM. Phase 2a builds the programmable layer on top: a Node service inside the VM that the Rust orchestrator (on the Mac Studio) can call over HTTP to drive the browser.

The service lives in `vm-service/` and deploys to the VM via rsync. It is the only component that depends on Playwright or touches the browser directly.

## Goals / Non-Goals

**Goals:**

- HTTP API that the Rust orchestrator can consume to navigate BBC Sounds, read the a11y tree, and trigger actions by ARIA role
- Manage a single long-lived Chromium browser instance (launch, reconnect, health)
- All browser interaction via accessibility tree — no CSS selectors
- Expose CDP port 9222 so development-time Playwright on macOS can connect for a11y tree exploration
- Simple enough to deploy with rsync and run with `node dist/index.js`

**Non-Goals:**

- Multi-browser or multi-tab session management — single browser context is sufficient
- Authentication or access control on the HTTP API — it's only reachable on the LAN between Mac Studio and VM
- Audio routing — that's a separate concern (Phase 4); this service only controls the browser
- BBC Sounds-specific logic (station mappings, search parsing) — that belongs in the Rust orchestrator; this service is a generic browser-control layer
- Production hardening (rate limiting, HTTPS, clustering) — solo developer, LAN-only

## Decisions

### Fastify over Express

Fastify has built-in JSON schema validation, better TypeScript support, and lower overhead. For a small service this isn't critical, but Fastify's plugin model keeps the code organised without boilerplate. Express would also work — this is a mild preference.

### Single persistent browser context

Playwright launches Chromium once at service startup. All requests operate on the same browser context and page. If the browser crashes, the health endpoint reports it and the service can relaunch. This avoids the complexity of managing browser pools and matches the use case (one user, one stream at a time).

### A11y tree as the interaction model

The proposal mandates this. The service exposes `ariaSnapshot()` output (YAML) and accepts actions as `{ role, name }` pairs for `getByRole()` locators. This keeps the API stable across BBC Sounds redesigns since ARIA roles are legally mandated.

### Playwright over Puppeteer

Playwright has first-class `ariaSnapshot()` and `getByRole()` — these are the core primitives. Puppeteer would require building equivalent a11y tree extraction manually. Playwright's Node binding is the canonical implementation (not a wrapper), which aligns with the DESIGN.md language choice rationale.

### BBC ID authentication via persistent storage context

BBC Sounds requires a BBC ID login for personalised content and some on-demand playback. Rather than automating the login flow on every startup (fragile — CAPTCHA, 2FA changes, rate limiting), the service uses Playwright's `storageState` to persist cookies and local storage to disk.

- **Initial login**: A one-time interactive login via the `/login` endpoint or a setup script. The user provides BBC ID credentials (email/password) via environment variables. The service automates the BBC ID sign-in flow through the a11y tree, then saves the storage state to a file on the VM.
- **Subsequent startups**: The browser context loads the saved storage state. If the session has expired (detected by a login redirect or missing session cookie), the service re-authenticates automatically using the stored credentials.
- **Credential storage**: `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` environment variables, loaded from a `.env` file on the VM (gitignored, never committed). The storage state file lives on the VM filesystem only.

This separates the common case (session cookie still valid, no login needed) from the rare case (session expired, re-auth required), keeping startup fast.

### Vitest for automated integration testing

Tests live in `vm-service/tests/` and run from the laptop against the VM service. Vitest over Jest because:
- Native TypeScript/ESM support without configuration gymnastics
- Faster execution, same assertion API
- Built-in `describe`/`it`/`expect` — no extra dependencies

Two test layers:
- **Unit tests**: Fastify's `inject()` method to test route handling without a browser (mock the Playwright calls)
- **Integration tests**: HTTP calls to the real service running in the VM, tagged with a `integration` test name pattern so they can be run separately. These require the VM to be up with VPN active.

### Deploy workflow: build local, rsync/scp fallback, conditional install, restart

During active development you deploy constantly, so the loop must be fast and zero-thought. One command: `npm run deploy` from `vm-service/`.

What it does:
1. `tsc` — build TypeScript to `dist/` on the laptop (fast, local)
2. `rsync` — sync `dist/`, `package.json`, and `package-lock.json` to the VM. If `rsync` is unavailable on the VM, fallback to `scp`.
3. **Conditional `npm install`** — compare a hash of `package-lock.json` on each side. Only run `npm install --production` on the VM when dependencies actually changed. This avoids a 5–10 second install on every deploy.
4. **VPN safety check** — set `nordvpn lan-discovery` to enabled before connecting UK VPN so SSH/LAN access survives VPN routing changes.
5. `ssh` — restart the systemd service (or kill/relaunch the process)

VM connection details (`VM_HOST`, `VM_USER`, `VM_DEPLOY_PATH`) live in `vm-service/.env` alongside the BBC ID credentials — one `.env` file for all VM-related config, gitignored.

The deploy script lives at `deploy/vm/deploy.sh` but is aliased as `npm run deploy` for convenience. No file watchers, no Docker, no CI — just a shell script that does the right thing.

### TypeScript with strict mode

Type safety for the HTTP API contract. The service is small (~200–300 lines) so the overhead is minimal and it prevents silly mistakes in the request/response shapes.

## Risks / Trade-offs

**Chromium memory usage on ARM VM** → The VM is lightweight by design. Chromium with BBC Sounds loaded will consume ~300–500MB. Monitor with the health endpoint; set a memory ceiling in the VM config if needed.

**Browser state drift** → If BBC Sounds shows a cookie banner, login prompt, or error overlay, commands may fail unexpectedly. → Mitigation: the `/snapshot` endpoint lets the orchestrator inspect current state before acting; the `/navigate` endpoint can reset to a known URL. Authentication state is checked and restored automatically.

**BBC ID login flow changes** → BBC may change their sign-in page structure, add CAPTCHA, or introduce 2FA. → Mitigation: login uses a11y tree locators (same stability argument as playback). Storage state persistence means login is rare. If automated login breaks, fall back to manual browser login via CDP and save the resulting storage state.

**Playwright version pinning** → Playwright bundles its own Chromium. Updating Playwright may change the bundled Chromium version, which could affect Widevine DRM support. → Pin Playwright version in `package.json`; test after any update.

**CDP reachability** → Playwright's headless shell may bind CDP to localhost (`127.0.0.1`) in the VM. → Use SSH tunnel from macOS (`ssh -L 9222:127.0.0.1:9222`) for `connectOverCDP` workflows.
