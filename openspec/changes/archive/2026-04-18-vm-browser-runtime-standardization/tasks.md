## 1. vm-service code (vm)

- [x] 1.1 In `vm-service/src/browser.ts`, remove the `process.env.CHROMIUM_PATH ??` fallback and hardcode the binary path to `/usr/bin/chromium`.
- [x] 1.2 Add a preflight check at the top of `launchBrowser()` that uses `fs.accessSync(binary, fs.constants.X_OK)` and `execSync('<binary> --version')`; on failure, log a clear message naming the binary and call `process.exit(1)` before any port is bound.
- [x] 1.3 Capture the parsed `--version` string (e.g., `"Chromium 147.0.7727.55"`) into the `BrowserHandle` alongside `browser` and `context`, and return it from `getBrowserStatus()` as `binary: { path, version }`.
- [x] 1.4 Update `vm-service/src/health.ts` so `HealthStatus.browser` includes the new `binary: { path, version }` field, and ensure `/status` in `vm-service/src/index.ts` surfaces it unchanged.
- [x] 1.5 After browser launch, run a one-shot `canPlayType('audio/mp4; codecs="mp4a.40.2"')` probe on the default page; if the result is anything other than `"probably"`, emit a Fastify `app.log.warn` line (do not exit).

## 2. vm-service deploy + install scripts (vm)

- [x] 2.1 In `deploy/vm/setup.sh`, inside the heredoc that writes `vm-service.service`, add `ExecStartPre=/bin/bash -c 'pkill -9 -f "node.*index\.js" || true; pkill -9 -f "/usr/bin/chromium" || true; pkill -9 -f "headless_shell" || true; sleep 1'` and make `KillMode=control-group` explicit in the `[Service]` block.
- [x] 2.2 In `deploy/vm/setup.sh`, before writing the new unit file, run the same `pkill` sequence as a one-time orphan cleanup on existing VMs (idempotent on fresh installs).
- [x] 2.3 In `deploy/vm/deploy.sh` line 70, replace the `systemctl restart ... || nohup ...` chain with a plain `sudo systemctl restart vm-service` that fails loudly on non-zero exit.
- [x] 2.4 Add a preflight check near the top of `deploy/vm/deploy.sh` (after the `.env` load) that SSHes to the VM and asserts `/usr/bin/chromium` exists and is executable; fail the deploy with a clear message if not.
- [x] 2.5 Remove any `npx playwright install chromium` invocation from the VM install/deploy path (grep `deploy/vm/` and `vm-service/package.json` scripts). Keep the `playwright` npm package itself.

## 3. Documentation (mac-studio / repo-wide)

- [x] 3.1 Update `deploy/vm/VM-REQUIREMENTS.md` to state the runtime contract explicitly: `/usr/bin/chromium` is required, no bundled Chromium is installed, vm-service fails fast if the binary is missing, and `/status` exposes `browser.binary.path` and `browser.binary.version`.
- [x] 3.2 Document the single-instance constraint (vm-service is a singleton on the VM; the `ExecStartPre` pkill assumes this) in `deploy/vm/VM-REQUIREMENTS.md`.

## 4. Verification (vm)

- [x] 4.1 On the VM, move `/usr/bin/chromium` temporarily (`sudo mv /usr/bin/chromium /usr/bin/chromium.bak`), run `sudo systemctl restart vm-service`, and confirm via `journalctl -u vm-service` that the service exits non-zero with the expected error message and does not bind port 3000. Restore the binary afterwards. [manual — requires VM access]
- [x] 4.2 On the VM, start a stray `node index.js` via `nohup` (or a stray `/usr/bin/chromium --remote-debugging-port=9222`), then run `sudo systemctl restart vm-service` and confirm the orphan is killed and the new instance binds cleanly. [manual — requires VM access]
- [x] 4.3 `curl http://<vm>:3000/status | jq '.browser.binary'` returns `{ "path": "/usr/bin/chromium", "version": "Chromium ..." }`. [manual — requires VM access]
- [x] 4.4 End-to-end: from the Mac Studio, trigger a BBC live page navigation + Play click via vm-service, and confirm the shadow-DOM media element reaches `readyState: 4` with advancing `currentTime` — same pass criterion as the codec spike. [manual — requires VM access]
