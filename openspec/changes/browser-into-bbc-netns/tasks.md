## 1. Spike — Chromium container + CDP-over-Gluetun-port-map (gate before any permanent changes)

- [x] 1.1 Author a draft `vm-service/chromium/Containerfile` (or chosen path): `FROM debian:trixie-slim`; `RUN apt-get update && apt-get install -y --no-install-recommends chromium xvfb ca-certificates && rm -rf /var/lib/apt/lists/*`; `ENTRYPOINT ["xvfb-run", "-a", "/usr/bin/chromium"]`; `CMD ["--remote-debugging-port=9222", "--remote-debugging-address=0.0.0.0", "--user-data-dir=/data", "--no-sandbox", "--disable-gpu", "--disable-blink-features=AutomationControlled"]`. Build locally as `radiobox-bbc-chromium:spike`.

## 2. Image build/push pipeline

- [x] 2.1 Promote the spike Containerfile into the repo at a permanent location (suggest `vm-service/chromium/Containerfile`; co-located with the service it supports). Pin tag scheme: `localhost/radiobox-bbc-chromium:debian-trixie-<YYYYMMDD>`.
- [x] 2.2 Add `deploy/satellite/build-and-push-chromium.sh`: builds the image on the laptop with the dated tag, saves with `podman save`, ships via `ssh ... sudo podman load`, verifies the tag is present on the guest. Idempotent (skip build if image with that exact tag already exists locally).
- [x] 2.3 Document the build/push flow in `deploy/satellite/README.md` under a new "Image build/push" section: when to rebuild, how the dated tag works, where the Containerfile lives.

## 3. Provisioner — Gluetun port-map and Chromium container systemd unit

- [x] 3.1 Edit `deploy/satellite/provision-guest.sh` to add `-p 127.0.0.1:9222:9222` to the `radiobox-gluetun.service` `ExecStart=` podman invocation. Idempotency preserved (the helper's `write_if_different` already handles this).
- [x] 3.2 Write a new systemd unit `/etc/systemd/system/radiobox-bbc-chromium.service`:
  - `[Unit] Description=Radiobox Chromium in bbc netns; Wants=network-online.target; After=radiobox-gluetun.service; Requires=radiobox-gluetun.service; BindsTo=radiobox-gluetun.service; PartOf=radiobox-gluetun.service`
  - `[Service] Type=simple; Restart=on-failure; RestartSec=5s; StartLimitIntervalSec=300s; StartLimitBurst=10; KillSignal=SIGTERM; TimeoutStopSec=10s`
  - `ExecStartPre=-/usr/bin/podman rm -f radiobox-bbc-chromium`
  - `ExecStart=/usr/bin/podman run --rm --replace --name radiobox-bbc-chromium --network=container:gluetun --mount type=tmpfs,destination=/data localhost/radiobox-bbc-chromium:<pinned-tag>`
  - `ExecStop=/usr/bin/podman stop -t 10 radiobox-bbc-chromium`
  - `[Install] WantedBy=multi-user.target`
- [x] 3.3 Wire `provision-guest.sh` to write the unit from 3.2, `systemctl daemon-reload`, and `systemctl enable --now radiobox-bbc-chromium.service`. The pinned image tag is read from an env var or a small constants block at the top of the script so 2.2's build/push step controls it.
- [x] 3.4 Emit structured log markers (`→ writing radiobox-bbc-chromium.service`, `✓ skipped (radiobox-bbc-chromium.service already current)`) consistent with the slice-2 pattern.
- [x] 3.5 Re-run `deploy/satellite/tests/idempotency.sh` end-to-end; confirm second run reports only `✓ skipped` for the new unit and the Gluetun port-map flag.

## 4. Bind-mount helper hygiene (verify-side, lower priority)

- [x] 4.1 Update `bind-bbc-netns.sh` so it polls for a live replacement Gluetun container PID (bounded ~10s) after a restart instead of failing immediately if `podman inspect` races the container recreate. Chromium-in-container does not depend on this for its own startup, but `verify.sh`'s `ip netns exec bbc ...` probes do.
- [x] 4.2 Make the helper verify the rebound `/var/run/netns/bbc` inode matches the new Gluetun PID before exiting 0; exit non-zero with a clear error if it does not match within the wait window.
- [x] 4.3 Add a forced-cycle smoke test to verify.sh: `systemctl restart radiobox-gluetun` and confirm the helper recovers without manual intervention.

## 4a. Probe E warm-up tolerance (pre-archive closeout)

- [x] 4a.1 In `deploy/satellite/verify.sh`'s Probe E (Gluetun health + kill-switch), wrap the existing assertions in a bounded warm-up retry: if the Gluetun systemd unit's Active-since is within the last 60s, poll the same checks with 5s back-off until they pass or 60s elapses; otherwise behave as today. Assertions themselves are unchanged.
- [x] 4a.2 Re-run `deploy/vm/deploy.sh` end-to-end (the path that was blocked); confirm Probe E passes without manual SSH and the rest of the deploy completes.
- [x] 4a.3 Re-run `deploy/satellite/tests/idempotency.sh`; second run still reports only `✓ skipped` for Probe E and the rest of the verify.sh changes.

## 5. vm-service — connect via CDP, no longer launches Chromium

- [x] 5.1 In `vm-service/src/browser.ts`, replace `chromium.launch({ ... })` with `chromium.connectOverCDP(process.env.CDP_URL ?? 'http://127.0.0.1:9222')`. Remove `executablePath`, `args`, the `assertBinaryReady()` call, and the `CHROMIUM_BINARY` constant — the binary now lives inside the container image.
- [x] 5.2 Wrap the connect call in an internal retry loop with bounded back-off (~30 seconds total, exponential e.g. 0.5s → 1s → 2s → 4s → 8s → 16s). On exhaustion, log the underlying error and `process.exit(1)` so systemd handles the longer-window restart.
- [x] 5.3 Replace the binary-version capture: instead of `execFileSync(CHROMIUM_BINARY, ['--version'])`, fetch version via the connected `Browser` (`browser.version()`) and surface it on the existing `getBrowserStatus()` shape. `binary.path` reports `/usr/bin/chromium` (the in-container path); make it env-overridable for tests.
- [x] 5.4 Move the codec-regression warning so it runs once after the CDP connect succeeds (against a fresh page in a fresh context), not at launch.
- [x] 5.5 Update the `disconnected` handler to log the disconnect reason and `process.exit(1)` (same as today). Ensure the systemd unit file for Fastify carries `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10` so a Gluetun-cycle-induced disconnect doesn't park the unit as `failed`.
- [x] 5.6 Update the `vm-service` systemd unit (provisioned by `deploy/vm/deploy.sh`) so it no longer wraps Node in `xvfb-run` (Xvfb belongs in the Chromium container now); add the rate-limit settings from 5.5.
- [x] 5.7 Encode the cutover sequencing in deploy: stop vm-service, ensure Gluetun has the `:9222` port-map, ensure the Chromium container is running, *then* start vm-service in `connectOverCDP` mode. Atomic transaction in the deploy script, not a manual operator dance.
- [x] 5.8 Update vitest tests in `vm-service/tests/` to mock `chromium.connectOverCDP` instead of `chromium.launch`; preserve coverage of the existing endpoint contracts and crash-on-disconnect behaviour.

## 6. Verify probes — container placement, CDP reachability, lifecycle

- [x] 6.1 Add a probe to `deploy/satellite/verify.sh` asserting `podman inspect radiobox-bbc-chromium --format '{{.HostConfig.NetworkMode}}'` reports a value indicating it shares Gluetun's netns (e.g. `container:gluetun`).
- [x] 6.2 Add a probe asserting the Chromium container's network-namespace inode matches Gluetun and `/var/run/netns/bbc`.
- [x] 6.3 Add a probe asserting `curl -sf http://127.0.0.1:9222/json/version` from root returns HTTP 200 with a JSON body containing `Browser` and `webSocketDebuggerUrl`.
- [x] 6.4 Add a probe asserting `curl -sf http://<guest-lan-ip>:9222/json/version` from the laptop FAILS (port not exposed beyond loopback).
- [x] 6.5 Add a probe asserting `ip netns exec bbc curl -sI --max-time 5 http://<host-lan-ip>` from inside `bbc` still fails (no LAN reachability — slice-2 invariant carried forward, now also exercised by the Chromium container's tenancy).
- [x] 6.6 Add a forced-cycle probe that runs `systemctl restart radiobox-gluetun` and asserts `http://127.0.0.1:9222/json/version` becomes reachable from root again within 30 seconds.
- [x] 6.7 Add an orphan-container probe: after a forced cycle, `podman ps -a --filter name=radiobox-bbc-chromium` shows exactly one container (the live one), no leaked stopped containers.
- [x] 6.8 Update verify.sh's failure messages to point at `radiobox-bbc-chromium.service` logs (`journalctl -u radiobox-bbc-chromium.service -n 50`) and the container logs (`podman logs radiobox-bbc-chromium`) for Chromium-side failures.

## 7. Live validation on the dev VM

- [x] 7.1 From the laptop, run `bash deploy/satellite/build-and-push-chromium.sh` to ship the image to the dev VM; capture logs for the PR description.
- [x] 7.2 Run `bash deploy/satellite/setup.sh` against the dev VM; capture logs.
- [x] 7.3 Run `bash deploy/satellite/verify.sh`; capture passing output from probes A–E (slice 2) AND the new probes from §6.
- [x] 7.4 Run `radiobox play radio4` from the laptop end-to-end (Tier 1/2 unchanged daily-driver invariant); confirm playback still works through the slice-2 SOCKS shim.
- [x] 7.5 Run a Tier 3 regression: an on-demand programme resolution flow that was documented as broken-until-slice-3 in slice 2's PR. Confirm it now succeeds with UK-routed egress.
- [x] 7.6 Run `deploy/vm/deploy.sh` end-to-end and confirm vm-service redeploys cleanly with the new Fastify-only (no Xvfb wrapper) unit, the verify gate passes, and Tier 3 still works after the redeploy.
- [x] 7.7 Manually exercise the cascading-restart path: `systemctl restart radiobox-gluetun` while a Tier 3 request is in flight; confirm the request fails with a clear error, Fastify is restarted by systemd, the Chromium container comes back, and the next request succeeds within 30 seconds.

## 8. Documentation

- [x] 8.1 Update `deploy/satellite/README.md`: add a "Slice 3 — Chromium container in bbc" section describing the new unit, the Gluetun port-map, the image-build/push helper, and operator-visible behaviour (Tier 3 now works; CDP visible at root `127.0.0.1:9222` for debug).
- [x] 8.2 Update `TODO.md` Current Progress: mark slice 3 in progress / done. Update slice-4 description to reflect the redrawn boundary (Fastify + Quadlets, not "containerise everything").
- [x] 8.3 Cross-reference: the Gluetun port-map pattern is now the canonical bbc-port-publish mechanism, and the image-build/push pipeline established here is what slice 4 inherits — note both in `deploy/satellite/README.md` as forward-looking context.

## 9. Spec sync

- [x] 9.1 After the change is merged, run the archive workflow to merge the `network-isolation` and `browser-control` deltas into `openspec/specs/`.
