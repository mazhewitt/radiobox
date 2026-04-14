## 1. Project scaffolding (vm)

- [ ] 1.1 Initialise `vm-service/` with `package.json`, TypeScript, and strict `tsconfig.json`
- [ ] 1.2 Add dependencies: Playwright, Fastify, and TypeScript dev tooling
- [ ] 1.3 Add Vitest as dev dependency, configure `vitest.config.ts` with separate unit/integration test patterns
- [ ] 1.4 Configure build script (`tsc`) and dev script (`tsx watch`)
- [ ] 1.5 Add `.gitignore` for `node_modules/`, `dist/`, Playwright browsers cache, `.env`, storage state file

## 2. Browser lifecycle (vm)

- [ ] 2.1 Implement `browser.ts` — launch headless Chromium with `--remote-debugging-port=9222`, expose a singleton browser/page instance
- [ ] 2.2 Load storage state from disk on launch if available (for persisting BBC ID session)
- [ ] 2.3 Add browser crash detection and relaunch logic on next request
- [ ] 2.4 Verify Chromium launches correctly on ARM Linux (test in VM)

## 3. BBC ID authentication (vm)

- [ ] 3.1 Implement `auth.ts` — BBC ID login flow using a11y tree locators (email field, password field, sign-in button)
- [ ] 3.2 Add storage state save/load — persist cookies and local storage to a file on disk after login
- [ ] 3.3 Add login redirect detection — detect when a navigation results in a BBC ID login page, re-authenticate automatically
- [ ] 3.4 Implement `POST /login` endpoint — trigger login using `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` env vars
- [ ] 3.5 Add `.env.example` with placeholder credentials, document setup in README

## 4. HTTP server and endpoints (vm)

- [ ] 4.1 Implement `index.ts` — Fastify server with JSON schema validation, wire up routes
- [ ] 4.2 Implement `POST /navigate` — navigate to URL, return page title and final URL
- [ ] 4.3 Implement `POST /snapshot` — `ariaSnapshot()` on selector (default `body`), return YAML
- [ ] 4.4 Implement `POST /action` — `getByRole()` with name (string or regex), click, return confirmation
- [ ] 4.5 Implement `POST /search` — navigate to BBC Sounds search, wait for results, return a11y snapshot
- [ ] 4.6 Implement `GET /status` — report health, current URL, page title, browser state, auth state
- [ ] 4.7 Implement `POST /evaluate` — `page.evaluate()` with script, return result or error
- [ ] 4.8 Add error handling for all endpoints — element not found, navigation failure, browser down, auth redirect

## 5. Health and status (vm)

- [ ] 5.1 Implement `health.ts` — structured health check including browser state, auth state, and VPN status
- [ ] 5.2 Wire health check into `/status` endpoint

## 6. Unit tests (laptop)

- [ ] 6.1 Set up Vitest with Fastify `inject()` for route-level unit tests (mocked Playwright)
- [ ] 6.2 Unit tests for `/navigate`, `/snapshot`, `/action` — request validation, error responses
- [ ] 6.3 Unit tests for `/login` — missing credentials, invalid credentials error paths
- [ ] 6.4 Unit tests for `/status` — various browser/auth states

## 7. Deployment (vm)

- [ ] 7.1 Add `VM_HOST`, `VM_USER`, `VM_DEPLOY_PATH` to `.env.example` alongside BBC ID credentials
- [ ] 7.2 Create `deploy/vm/deploy.sh` — build locally (`tsc`), rsync `dist/` + `package.json` + `package-lock.json` to VM, conditionally `npm install --production` only when lock file hash changed, restart service via SSH
- [ ] 7.3 Add `npm run deploy` script to `vm-service/package.json` that calls `deploy/vm/deploy.sh`
- [ ] 7.4 Create `deploy/vm/setup.sh` — one-time VM provisioning: install Node 20+, Playwright dependencies, create systemd service, create `.env` from `.env.example`
- [ ] 7.5 Deploy to VM and verify service starts and `/status` responds

## 8. Integration tests (laptop → vm, requires VPN)

- [ ] 8.1 Create integration test config — VM base URL from env var (`VM_SERVICE_URL`), longer timeouts, `integration` file pattern
- [ ] 8.2 Test `POST /login` — authenticate with BBC ID, verify storage state is saved
- [ ] 8.3 Test `POST /navigate` to BBC Sounds live radio page — verify page loads behind VPN
- [ ] 8.4 Test `POST /snapshot` on BBC Sounds — verify a11y tree contains expected ARIA roles
- [ ] 8.5 Test `POST /action` — click a play button by role/name, verify playback starts
- [ ] 8.6 Test `POST /search` with a known programme name, verify results in snapshot
- [ ] 8.7 Test session persistence — restart service, verify BBC ID session is restored from storage state
- [ ] 8.8 Test CDP connection from macOS Playwright (`browser.connectOverCDP`) for dev workflow
- [ ] 8.9 Add `npm run test:unit` and `npm run test:integration` scripts to `package.json`
