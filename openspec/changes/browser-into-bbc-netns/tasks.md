## 1. Spike — CDP-over-Gluetun-port-map (gate before any unit work)

- [ ] 1.1 On the dev VM, manually edit the running Gluetun container (or its systemd unit) to add `-p 127.0.0.1:9222:9222`; restart Gluetun; confirm verify.sh probes A/B/C/D/E still pass.
- [ ] 1.2 Manually launch `xvfb-run -a /usr/bin/chromium --remote-debugging-port=9222 --remote-debugging-address=0.0.0.0 --user-data-dir=/tmp/spike-profile --no-sandbox --disable-gpu --disable-blink-features=AutomationControlled` inside `bbc` via `nsenter --net=/var/run/netns/bbc`; verify CDP is reachable from root at `http://127.0.0.1:9222/json/version`.
- [ ] 1.3 From root netns on the laptop (or guest), run a minimal Playwright script that calls `chromium.connectOverCDP('http://<guest>:9222')` (using an `ssh -L 9222:127.0.0.1:9222` tunnel from laptop), opens a page, navigates to `https://www.bbc.co.uk/sounds`, snapshots the a11y tree, and exits cleanly.
- [ ] 1.4 Repeat 1.3 in a loop (10 navigations) while watching for CDP buffering/disconnect/timeout symptoms in Playwright's debug output (`DEBUG=pw:protocol`).
- [ ] 1.5 **Decision gate.** If 1.4 surfaces no CDP-over-port-map issues, proceed with the rest of the slice as designed. If it surfaces issues, escalate the design's documented fallback (`socat`-bridged unix socket) for slice 3 only and revisit when slice 4 forces port-map adoption.
- [ ] 1.6 Tear down the spike: stop the manual Chromium, revert the Gluetun port-map edit, confirm verify.sh probes still pass.

## 2. Provisioner — Gluetun port-map and Chromium-in-bbc unit

- [ ] 2.1 Edit `deploy/satellite/provision-guest.sh` to add `-p 127.0.0.1:9222:9222` to the `radiobox-gluetun.service` `ExecStart=` podman invocation; idempotency preserved.
- [ ] 2.2 Add an `xvfb-cleanup.sh` helper at `/usr/local/lib/radiobox-bbc-netns/xvfb-cleanup.sh` that walks `/tmp/.X11-unix/X<n>` and `/tmp/.X<n>-lock`, removes pairs whose owning PID (parsed from the lock file) is no longer alive, and logs each removal.
- [ ] 2.3 Write a new systemd unit `/etc/systemd/system/radiobox-bbc-chromium.service` with `NetworkNamespacePath=/var/run/netns/bbc`, `BindsTo=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `RuntimeDirectory=radiobox-bbc-chromium`, `ExecStartPre=` checking `/usr/bin/chromium -x` and capturing `--version`, `ExecStart=/usr/bin/xvfb-run -a /usr/bin/chromium --remote-debugging-port=9222 --remote-debugging-address=0.0.0.0 --user-data-dir=%t/radiobox-bbc-chromium --no-sandbox --disable-gpu --disable-blink-features=AutomationControlled`, `ExecStopPost=/usr/local/lib/radiobox-bbc-netns/xvfb-cleanup.sh`, `KillSignal=SIGTERM`, `TimeoutStopSec=10s`, `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`.
- [ ] 2.4 Wire `provision-guest.sh` to install `xvfb` package (if not already present from earlier slices), write the helper from 2.2, write the unit from 2.3, and `systemctl enable --now radiobox-bbc-chromium.service`.
- [ ] 2.5 Emit structured log markers (`→ writing radiobox-bbc-chromium.service`, `✓ skipped (radiobox-bbc-chromium.service already current)`) consistent with the existing slice-2 pattern.
- [ ] 2.6 Re-run `deploy/satellite/tests/idempotency.sh` end-to-end; confirm second run reports only `✓ skipped` for the new unit and helper.

## 3. vm-service — connect via CDP, no longer launches Chromium

- [ ] 3.1 In `vm-service/src/browser.ts`, replace `chromium.launch({ ... })` with `chromium.connectOverCDP(process.env.CDP_URL ?? 'http://127.0.0.1:9222')`; remove `executablePath`, `args`, and the `assertBinaryReady()` call.
- [ ] 3.2 Wrap the connect call in an internal retry loop with bounded back-off (~30 seconds total, exponential e.g. 0.5s → 1s → 2s → 4s → ...); on exhaustion, log the underlying error and `process.exit(1)` so systemd handles the longer-window restart.
- [ ] 3.3 Replace the binary-version capture: instead of `execFileSync(CHROMIUM_BINARY, ['--version'])`, fetch version via the connected `Browser` (e.g. `browser.version()`) and surface it on the existing `getBrowserStatus()` shape; keep `binary.path` as `/usr/bin/chromium` (configurable via env for tests).
- [ ] 3.4 Move the codec-regression warning so it runs once after the CDP connect succeeds (against a fresh page in a fresh context), not at launch.
- [ ] 3.5 Update the `disconnected` handler to log the disconnect reason and `process.exit(1)` (same as today) — but ensure the systemd unit file for Fastify carries `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10` so a Gluetun-cycle-induced disconnect doesn't park the unit as `failed`.
- [ ] 3.6 Update `vm-service` unit (provisioned by `deploy/vm/deploy.sh`) so it no longer wraps Node in `xvfb-run` (Xvfb belongs with Chromium now); add the rate-limit settings from 3.5.
- [ ] 3.7 Update vitest tests in `vm-service/tests/` to mock `chromium.connectOverCDP` instead of `chromium.launch`; preserve coverage of the existing endpoint contracts and crash-on-disconnect behaviour.

## 4. Verify probes — namespace placement, CDP reachability, leak resistance

- [ ] 4.1 Add a probe to `deploy/satellite/verify.sh` asserting `ip netns identify $(pgrep -f /usr/bin/chromium)` returns `bbc`.
- [ ] 4.2 Add a probe asserting `curl -sf http://127.0.0.1:9222/json/version` from root returns HTTP 200 with a JSON body containing `Browser` and `webSocketDebuggerUrl`.
- [ ] 4.3 Add a probe asserting `curl -sf http://<guest-lan-ip>:9222/json/version` from the laptop FAILS (port not exposed beyond loopback).
- [ ] 4.4 Add a probe asserting `ip netns exec bbc curl -sI --max-time 5 http://<host-lan-ip>` from inside `bbc` still fails (no LAN reachability — slice-2 invariant carried forward, now also exercised by Chromium's tenancy).
- [ ] 4.5 Add a forced-cycle probe that runs `systemctl restart radiobox-gluetun` and asserts `http://127.0.0.1:9222/json/version` becomes reachable from root again within 30 seconds.
- [ ] 4.6 Add a leak-resistance probe: run the forced-cycle probe ten times back-to-back with 5-second pauses; on the eleventh, assert CDP is reachable AND `ls /tmp/.X11-unix/` shows at most one live socket.
- [ ] 4.7 Update verify.sh's failure messages to point at `radiobox-bbc-chromium.service` logs (`journalctl -u radiobox-bbc-chromium.service -n 50`) for Chromium-side failures.

## 5. Live validation on the dev VM

- [ ] 5.1 From the laptop, run `bash deploy/satellite/setup.sh` against the existing Multipass Ubuntu 24.04 dev VM; capture logs for the PR description.
- [ ] 5.2 Run `bash deploy/satellite/verify.sh`; capture passing output from probes A–E (slice 2) AND the new probes from §4.
- [ ] 5.3 Run `radiobox play radio4` from the laptop end-to-end (Tier 1/2 unchanged daily-driver invariant); confirm playback still works through the slice-2 SOCKS shim.
- [ ] 5.4 Run a Tier 3 regression: an on-demand programme resolution flow (e.g. `radiobox play "Desert Island Discs"` or whatever the current Tier 3 entry point is) that was documented as broken-until-slice-3 in slice 2's PR; confirm it now succeeds with UK-routed egress.
- [ ] 5.5 Run `deploy/vm/deploy.sh` end-to-end and confirm vm-service redeploys cleanly with the new Fastify-only (no Xvfb wrapper) unit, the verify gate passes, and Tier 3 still works after the redeploy.
- [ ] 5.6 Manually exercise the cascading-restart path: `systemctl restart radiobox-gluetun` while a Tier 3 request is in flight; confirm the request fails with a clear error, Fastify is restarted by systemd, and the next request succeeds within 30 seconds.

## 6. Documentation

- [ ] 6.1 Update `deploy/satellite/README.md`: add a "Slice 3 — browser in bbc" section describing the new unit, the port-map, and operator-visible behaviour (Tier 3 now works; CDP visible at root `127.0.0.1:9222` for debug).
- [ ] 6.2 Update `TODO.md` Current Progress section: mark slice 3 in progress / done.
- [ ] 6.3 Cross-reference: in slice 4's eventual proposal, the Gluetun port-map pattern is now the canonical bbc-port-publish mechanism — note this in `deploy/satellite/README.md` as forward-looking context.

## 7. Spec sync

- [ ] 7.1 After the change is merged, run the archive workflow to merge the `network-isolation` and `browser-control` deltas into `openspec/specs/`.
