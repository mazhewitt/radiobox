## 1. Operator-facing config + documentation (laptop)

- [x] 1.1 In `vm-service/.env` (or a new `deploy/satellite/.env` if cleaner), document the keys Gluetun needs: `NORDVPN_ACCESS_TOKEN` (or equivalent NordVPN WireGuard private key per Gluetun's NordVPN config flavour), `GLUETUN_VPN_COUNTRIES=United Kingdom`, `GLUETUN_FIREWALL=on`. Pick whichever Gluetun config flavour is most stable (token-based wins if both work).
- [x] 1.2 Create `deploy/satellite/README.md`: name `deploy/satellite/` as the canonical deploy directory; document the operator flow (`bash deploy/satellite/setup.sh` from the laptop); list the env keys; reference `deploy/satellite/verify.sh` for re-checking; cross-link to DESIGN.md §Network isolation. Note that `deploy/vm/` stays in place until slice 10.

## 2. On-guest provisioner (`deploy/satellite/provision-guest.sh`)

- [x] 2.1 Create `deploy/satellite/provision-guest.sh` — runs **on the guest, as root**. Self-contained bash script; does not depend on `deploy/lib/` (that lib is laptop-side).
- [x] 2.2 Step: install Podman via `apt-get install -y podman uidmap`, guarded by `command -v podman` for idempotency.
- [x] 2.3 Step: pull a pinned-tag Gluetun image, trying `ghcr.io/qdm12/gluetun:v3.x.y` first and falling back to `docker.io/qmcgaw/gluetun:v3.x.y` on failure; log which source was used and retag it locally so the unit stays registry-agnostic. Idempotent (pull is a no-op if the local tag already exists).
- [x] 2.4 Step: write a systemd unit `/etc/systemd/system/radiobox-gluetun.service` that runs `podman run --rm --name gluetun --cap-add=NET_ADMIN --device=/dev/net/tun --env-file <env path> localhost/radiobox-gluetun:<tag>` (the registry-agnostic local alias produced by 2.3) with the required NordVPN env keys. `EnvironmentFile=` points at a root-owned env file the script writes from the operator's input. `ExecStartPost=` re-binds the netns (see 2.6). Idempotent (don't recreate the unit if its content is identical). **Note:** if 2.4 was previously implemented against `qmcgaw/gluetun:<tag>` directly, update the unit's `ExecStart=` image reference to the local alias so it works whether the pull came from GHCR or Docker Hub.
- [x] 2.5 Step: `systemctl enable --now radiobox-gluetun.service`. Wait (with a timeout) for the container to report ready (look for Gluetun's "VPN is up" log marker, or its container health endpoint).
- [x] 2.6 Step: write a sibling systemd unit `/etc/systemd/system/radiobox-bbc-netns.service` with `BindsTo=radiobox-gluetun.service After=radiobox-gluetun.service`. Its `ExecStart=` does `mkdir -p /var/run/netns; ln -sf /proc/$(podman inspect -f '{{.State.Pid}}' gluetun)/ns/net /var/run/netns/bbc` (or the `mount --bind` equivalent — pick whichever is more reliable). `enable --now` it.
- [x] 2.7 Step: stop and disable `nordlynxd` and any associated Nord systemd services (`nordvpn`, `nordvpnd`). Snapshot the prior state in a backup file (`/var/lib/radiobox/pre-slice-2-nordvpn-state.txt`) so rollback is straightforward.
- [x] 2.8 Step: snapshot the root netns default route before and after; assert it has not changed.
- [x] 2.9 Emit structured log lines (`→ installing podman`, `→ starting gluetun`, `✓ skipped (already running)`) so idempotent re-runs are visually obvious.
- [x] 2.10 Exit non-zero on any unexpected failure; exit 0 on a successful or fully-idempotent run.

## 3. Bbc-side SOCKS proxy

- [x] 3.1 Decide on the SOCKS implementation: use a tiny `microsocks` service inside `bbc` on `127.0.0.1:1080` plus a root-netns `socat` relay on root `127.0.0.1:1080`. Document the bridge in design.md.
- [x] 3.2 Add both bridge services to `provision-guest.sh`: install the needed guest packages (`microsocks`, `socat`, `netcat-openbsd`) and write `radiobox-bbc-socks.service` (inside `bbc`) plus `radiobox-bbc-socks-relay.service` (root loopback relay into `bbc`).
- [x] 3.3 Document the bbc-side SOCKS port and the operator's new laptop command (`ssh -L 1080:localhost:1080 -N <vm-user>@<vm-host>`) in `deploy/satellite/README.md`.

## 4. Laptop orchestrator (`deploy/satellite/setup.sh`)

- [x] 4.1 Create `deploy/satellite/setup.sh`, sourcing `deploy/lib/remote.sh`. Read the same `vm-service/.env` convention that `deploy/vm/deploy.sh` uses so both scripts target the same guest without a second config file.
- [x] 4.2 Step: read NordVPN credentials + Gluetun env keys from the laptop-side env file; assemble a guest-side env file; transfer it to the guest with mode 0600 owner root via `copy_guest_env_file`.
- [x] 4.3 Step: transfer `deploy/satellite/provision-guest.sh` to the guest (to `/tmp/radiobox-provision-guest.sh`) and execute it as root via `run_remote_root`, streaming logs back.
- [x] 4.4 Step: after provisioning returns 0, invoke `deploy/satellite/verify.sh` and exit non-zero if any probe fails.
- [x] 4.5 Ensure `setup.sh` is safe to re-run from the laptop at any time; re-running on a provisioned host produces only `✓ skipped` log lines from the guest and 0 exit.

## 5. Validation (`deploy/satellite/verify.sh`)

- [x] 5.1 Update Probe D in the existing `verify.sh`: instead of asserting the bbc namespace contains `lo` and `wg0`, assert it contains the interface(s) Gluetun creates (likely `lo` and `tun0`; confirm empirically). Also assert that `/var/run/netns/bbc` is bound to the running Gluetun container's network namespace (compare inodes / readlink).
- [x] 5.2 Add Probe E (Gluetun health + kill-switch): assert the `radiobox-gluetun.service` is `active`, the Gluetun container reports a healthy NordVPN connection (parse `podman logs` for the "VPN is up" marker, or hit Gluetun's health endpoint if exposed), and the kill-switch firewall env is enabled. Aggregate failures into the existing summary block.
- [x] 5.3 Probes A (`ip netns exec bbc curl … ifconfig.co/country-iso == GB`), B (root informational), and C (no LAN from bbc) carry over from the existing `verify.sh` unchanged. Verify they still pass under the Gluetun architecture.
- [x] 5.4 Update the failure message of `verify.sh` to point at `deploy/satellite/setup.sh` (already does) and at the `radiobox-gluetun.service` log path for Gluetun-specific failures.

## 6. Wire `deploy.sh` to require provisioning

- [x] 6.1 Confirm `deploy/vm/deploy.sh` already invokes `deploy/satellite/verify.sh` as a prerequisite check (carried over from earlier iteration); update the failure message if needed to reference the Gluetun architecture.
- [x] 6.2 Regression-validate: on a Gluetun-provisioned VM, `deploy/vm/deploy.sh` succeeds end-to-end with the verify gate in place.

## 7. Idempotency test

- [x] 7.1 Update `deploy/satellite/tests/idempotency.sh` to invoke `deploy/satellite/setup.sh` twice; capture guest-side log of each run; assert the second run contains no `→ installing …` / `→ starting …` lines, only `✓ skipped` markers.
- [x] 7.2 Document the manual idempotency-test procedure in `deploy/satellite/README.md` (CI cannot easily spawn netns-capable, container-capable VMs).

## 8. Laptop-side LocalMpv path (unchanged Rust surface)

- [x] 8.1 Update `deploy/satellite/README.md` under a "Laptop-side configuration" section to document the new operator command: `ssh -L 1080:localhost:1080 -N <vm-user>@<vm-host>`.
- [x] 8.2 Verify by code inspection that the existing LocalMpv path still works unchanged against the bridge because `SOCKS_PROXY=socks5://localhost:1080` remains the same; no Rust code or tests should change in this slice.

## 9. Live validation on the dev VM

- [x] 9.1 From the laptop, run `bash deploy/satellite/setup.sh` against the current Multipass Ubuntu 24.04 VM (with NordVPN credentials supplied in `vm-service/.env`); capture logs for the PR description.
- [x] 9.2 Run `bash deploy/satellite/verify.sh`; capture passing output from all five probes (A, B, C, D, E).
- [x] 9.3 Run `radiobox play radio4` from the laptop end-to-end; confirm UK-routed playback works through the new bbc-side SOCKS proxy + `ssh -L` shim.
- [x] 9.4 Run `deploy/vm/deploy.sh` end-to-end and confirm vm-service is redeployed and the verify gate passes.
- [x] 9.5 Run `deploy/satellite/tests/idempotency.sh`; capture logs showing the second run is a no-op.
- [x] 9.6 Manually exercise the Tier 3 known-broken regression (e.g. attempt an on-demand programme) and confirm the failure mode is clean (Chromium reports no UK egress) rather than silently leaking. Document the result in the PR description as expected-broken-until-slice-3.

## 10. Spec sync

- [ ] 10.1 After implementation is merged, run the archive workflow to merge the `network-isolation` delta into `openspec/specs/`.
