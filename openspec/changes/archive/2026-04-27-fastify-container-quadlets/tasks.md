## 1. Quadlet spike — gate before any permanent changes (vm)

- [ ] 1.1 On the dev VM, hand-author throwaway `radiobox-gluetun.container` and `radiobox-bbc-chromium.container` files in `/etc/containers/systemd/` that mirror the existing slice-2/3 hand-written units (same image tags, same env file, same port-maps, same `Network=container:radiobox-gluetun` for Chromium).
- [ ] 1.2 `systemctl daemon-reload`; confirm `systemctl cat radiobox-gluetun.service` and `systemctl cat radiobox-bbc-chromium.service` resolve to the Quadlet generator output.
- [ ] 1.3 `systemctl stop` the existing hand-written `.service` units, then `systemctl start radiobox-gluetun.service radiobox-bbc-chromium.service` (Quadlet-generated). Confirm both come up clean.
- [ ] 1.4 Run `bash deploy/satellite/verify.sh` against the spiked guest and confirm all slice-2/3 probes pass against the Quadlet-generated units (especially the Gluetun-cycle and orphan-container probes).
- [ ] 1.5 Run `radiobox play radio4` end-to-end through the slice-2 SOCKS shim, and run a Tier 3 regression. Confirm both still work.
- [ ] 1.6 If 1.4 or 1.5 fails, document the gap in `design.md` Open Questions and decide whether to adjust D1/D3 before proceeding. If they pass, tear the spike down (`systemctl stop`, restore the hand-written `.service` units, remove the spike `.container` files) and proceed.

## 2. Fastify Containerfile + image build/push helper (laptop + vm)

- [x] 2.1 Author `vm-service/Containerfile`: base on a Node 22 LTS slim image (e.g. `node:22-bookworm-slim`), `WORKDIR /app`, copy `package.json`/`package-lock.json` and `npm ci --omit=dev --ignore-scripts`, copy the built `dist/` and `bbc-netns-radiobox-vm.conf`, declare `EXPOSE 3000`, set `ENTRYPOINT ["node", "dist/index.js"]` (or whatever the canonical entry path is in `dist/`).
- [x] 2.2 Add `vm-service/.dockerignore` excluding `node_modules`, `tests`, `test_output*.log`, `bbc-storage-state.json`, `.env`, `dist/` (the build step inside CI/laptop is responsible for producing `dist/` before `podman build`, so the laptop's existing `dist/` is what gets copied — but `.dockerignore` keeps stale local builds out of unrelated rebuilds).
- [x] 2.3 Confirm `vm-service/src/index.ts` defaults to `HOST=0.0.0.0` and `PORT=3000`. No code change expected; if a default is wrong, fix it now.
- [x] 2.4 Author `deploy/satellite/build-and-push-vm-service.sh`, near-clone of `build-and-push-chromium.sh`. Tag scheme `localhost/radiobox-vm-service:debian-trixie-<YYYYMMDD>`. Build → `podman save` → ship via `ssh ... sudo podman load`. Idempotent skip when the dated tag already exists locally.
- [x] 2.5 Run `bash deploy/satellite/build-and-push-vm-service.sh` against the dev VM; capture build/push logs for the PR description.
- [x] 2.6 On the dev VM, `podman image exists localhost/radiobox-vm-service:<tag>` returns 0; `podman run --rm <tag> /bin/sh -c 'command -v chromium || echo absent'` prints `absent`.

## 3. Quadlet `.container` files in repo (satellite)

- [x] 3.1 Create `deploy/satellite/quadlets/radiobox-gluetun.container` translating the existing slice-2 hand-written unit. Include `[Unit]` (description, ordering), `[Container]` (`Image=localhost/radiobox-gluetun:<tag>`, `EnvironmentFile=/etc/radiobox/gluetun.env`, `PublishPort=127.0.0.1:9222:9222`, `PublishPort=127.0.0.1:3000:3000`, `Environment=FIREWALL_INPUT_PORTS=9222,3000`, capabilities, devices, the bind-mount that materialises `/var/run/netns/bbc`), `[Service]` (restart policy), `[Install]` (`WantedBy=multi-user.target`).
- [x] 3.2 Create `deploy/satellite/quadlets/radiobox-bbc-chromium.container` translating the existing slice-3 hand-written unit. `[Unit]` includes `After=radiobox-gluetun.service`, `Requires=radiobox-gluetun.service`, `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`. `[Container]` includes `Image=localhost/radiobox-bbc-chromium:<tag>`, `Network=container:radiobox-gluetun`, `Mount=type=tmpfs,destination=/data`, `ContainerName=radiobox-bbc-chromium`. `[Service]` includes `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. `[Install]` `WantedBy=multi-user.target`.
- [x] 3.3 Create `deploy/satellite/quadlets/radiobox-vm-service.container`. `[Unit]` includes `After=radiobox-bbc-chromium.service`, `Wants=radiobox-bbc-chromium.service`. `[Container]` includes `Image=localhost/radiobox-vm-service:<tag>`, `Network=host`, `EnvironmentFile=/etc/radiobox/vm-service.env`, `Volume=/var/lib/radiobox/bbc-storage-state.json:/app/bbc-storage-state.json:Z`, `ContainerName=radiobox-vm-service`. `[Service]` includes `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. `[Install]` `WantedBy=multi-user.target`.
- [x] 3.4 Pin the image-tag in each `.container` file via a placeholder token (e.g. `__VM_SERVICE_IMAGE_TAG__`) that the provisioner substitutes at install time — same pattern slice 3 used for the Chromium tag. Document the placeholders at the top of each file.
- [x] 3.5 Confirm each `.container` file's leading comment block names the source-of-truth, the placeholder tokens, and the canonical `systemctl` unit name it generates.

## 4. Provisioner — install Quadlets, remove legacy `.service` files (satellite)

- [x] 4.1 Edit `deploy/satellite/provision-guest.sh`: add an `install_quadlet_unit` helper that takes a `.container` source path, a destination path under `/etc/containers/systemd/`, and a substitution map for image tags; uses the existing `write_if_different` shape so re-runs are idempotent.
- [x] 4.2 Replace the existing inline `radiobox-gluetun.service` and `radiobox-bbc-chromium.service` writers with calls to `install_quadlet_unit` for the new `.container` sources.
- [x] 4.3 Add a call to install `radiobox-vm-service.container`. Ensure the host paths it references (`/etc/radiobox/vm-service.env`, `/var/lib/radiobox/bbc-storage-state.json`) are created with appropriate ownership and permissions earlier in the provisioner.
- [x] 4.4 Add an explicit cleanup step that removes `/etc/systemd/system/radiobox-gluetun.service`, `/etc/systemd/system/radiobox-bbc-chromium.service`, and `/etc/systemd/system/vm-service.service` if they exist. Idempotent (`rm -f`); logs each removal explicitly.
- [x] 4.5 After all Quadlet sources are in place and legacy files are removed, run `systemctl daemon-reload` once, then `systemctl reset-failed` for the three units, then `systemctl enable --now` for the three Quadlet-generated `.service` names.
- [x] 4.6 Emit slice-2/3-style structured log markers (`→ writing radiobox-vm-service.container`, `✓ skipped (radiobox-vm-service.container already current)`, `→ removed legacy /etc/systemd/system/vm-service.service`) for every step.
- [x] 4.7 Re-run `deploy/satellite/tests/idempotency.sh`; confirm second run reports only `✓ skipped` and no legacy-file removals.

## 5. Verifier probes — Quadlet sources, Fastify reachability (satellite)

- [x] 5.1 In `deploy/satellite/verify.sh`, add a probe asserting `/etc/containers/systemd/radiobox-gluetun.container`, `/etc/containers/systemd/radiobox-bbc-chromium.container`, and `/etc/containers/systemd/radiobox-vm-service.container` exist and contain the expected substituted image tags.
- [x] 5.2 Add a probe asserting that for each of the three units, `systemctl cat <unit>` references a Quadlet generator path (e.g. `/run/systemd/generator/<name>.service`) — proves the unit is Quadlet-sourced, not hand-written.
- [x] 5.3 Add a probe asserting `/etc/systemd/system/radiobox-gluetun.service`, `/etc/systemd/system/radiobox-bbc-chromium.service`, and `/etc/systemd/system/vm-service.service` do NOT exist (legacy cleanup probe).
- [x] 5.4 Add a probe asserting `curl -sf http://<guest-lan-ip>:3000/health` from the laptop returns HTTP 200 with the slice-3 response shape (Fastify-in-container LAN reachability).
- [x] 5.5 Add a probe asserting `podman inspect radiobox-vm-service --format '{{.HostConfig.NetworkMode}}'` reports `host`.
- [x] 5.6 Add a probe asserting `ss -lntp` in root shows the Gluetun port-publish on loopback :3000 (proves the forward-looking port-map is bound), AND `0.0.0.0:3000` is held by the Fastify container (proves Fastify's `Network=host` bind worked).
- [x] 5.7 Update verify.sh failure messages to point at `journalctl -u radiobox-vm-service.service -n 50` and `podman logs radiobox-vm-service` for Fastify-side failures.

## 6. deploy/vm/deploy.sh — collapse to image-build + load + restart (vm)

- [x] 6.1 Delete the `sync_payload`, `install_dependencies_if_needed`, `refresh_vm_service_unit`, and `prepare_browser_runtime` functions from `deploy/vm/deploy.sh`.
- [x] 6.2 Add a new function that invokes `deploy/satellite/build-and-push-vm-service.sh` (or inlines the same build/push logic) so a single `deploy/vm/deploy.sh` call rebuilds the image when needed.
- [x] 6.3 Add a new function that syncs `vm-service/.env` to `/etc/radiobox/vm-service.env` on the guest with the right ownership and `0640` permissions.
- [x] 6.4 Replace the final restart block with `run_remote_root "systemctl restart radiobox-vm-service.service"` followed by a bounded health-poll against `http://<guest-lan-ip>:3000/health`.
- [x] 6.5 Confirm `verify_network_isolation` still runs as the prerequisite check (now also gating Fastify's Quadlet, by extension of §5 probes).

## 7. vm-service code adjustments (laptop)

- [x] 7.1 Confirm `vm-service/src/browser.ts` still defaults `CDP_URL` to `http://127.0.0.1:9222` and uses `connectOverCDP`. With `Network=host` for Fastify, this resolves to root loopback unchanged.
- [x] 7.2 Confirm `STORAGE_STATE_PATH` resolves to a path that, inside the container, matches the `Volume=` mount declared in §3.3. Update default to the in-container path (e.g. `/app/bbc-storage-state.json`).
- [x] 7.3 Update `vm-service/tests/` Vitest fixtures so any path-dependent assertions match the in-container path. Run `npm test` and confirm green.
- [x] 7.4 Confirm `vm-service/package.json`'s `start` and `build` scripts are still consistent with the Containerfile's `ENTRYPOINT`.

## 8. Live validation on the dev VM (vm)

- [x] 8.1 From the laptop, run `bash deploy/satellite/build-and-push-vm-service.sh` (and re-run `build-and-push-chromium.sh` if the Chromium image isn't current). Capture logs.
- [x] 8.2 Run `bash deploy/satellite/setup.sh` against the dev VM. Capture logs; confirm the legacy `.service` removal lines and the three Quadlet install lines all appear.
- [x] 8.3 Run `bash deploy/satellite/verify.sh`. Capture passing output for slice-2/3 probes A–E plus the new Quadlet/Fastify probes from §5.
- [x] 8.4 Run `radiobox play radio4` from the laptop end-to-end (Tier 1/2 daily-driver invariant); confirm playback works through the slice-2 SOCKS shim with the new Fastify-in-container.
- [x] 8.5 Run a Tier 3 regression (an on-demand programme resolution flow); confirm UK egress still works and the Sounds session is preserved across the Fastify container restart.
- [x] 8.6 Run `bash deploy/vm/deploy.sh` end-to-end with a deliberate code change to vm-service (e.g. add a comment to `index.ts`); confirm the new image is built, loaded, and the restarted Fastify container surfaces the change in `/health` (or however the version is reported).
- [x] 8.7 Manually exercise the cascading-restart path: `systemctl restart radiobox-gluetun` while a Tier 3 request is in flight. Confirm the Quadlet `BindsTo` cascade restarts Chromium and that Fastify's `connectOverCDP` retry recovers within 30s. Confirm `radiobox-vm-service` (Network=host) is unaffected by the cascade — it does not restart, just reconnects to CDP.
- [x] 8.8 Manually exercise the storage-state persistence path: capture an authenticated session, restart `radiobox-vm-service`, confirm `/status` reports `session.authenticated: true` without re-login. Then run `deploy/vm/deploy.sh` with a new image tag and re-confirm.

## 9. Documentation (laptop)

- [x] 9.1 Add an "Image build/push — vm-service" section to `deploy/satellite/README.md`, mirroring the existing Chromium section.
- [x] 9.2 Add a "Quadlets" section to `deploy/satellite/README.md` describing the unit-source layout (`deploy/satellite/quadlets/*.container` → `/etc/containers/systemd/`), the placeholder-token substitution, and how to regenerate units after editing (edit the `.container` source, re-run `deploy/satellite/setup.sh`).
- [x] 9.3 Update `TODO.md` Current Progress: mark slice 4 in progress / done. Update the Slice 5 description to reference the inherited Quadlet pattern as the install mechanism for the orchestrator container.
- [x] 9.4 Add a brief note in `DESIGN.md` Current state acknowledging that Fastify is now containerised and Quadlet-managed, so the only remaining "bare service" delta vs the target is the orchestrator location (Pi vs laptop).

## 10. Spec sync

- [ ] 10.1 After the change is merged and validated, run the archive workflow to merge the `vm-service-packaging`, `network-isolation`, and `browser-control` deltas into `openspec/specs/`.
