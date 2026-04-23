## 1. Extract shared deploy helpers into `deploy/lib/`

- [ ] 1.1 Create `deploy/lib/remote.sh` containing the transport and env helpers currently inlined in `deploy/vm/deploy.sh`: `log`, `die`, `require_command`, `read_env_value`, `append_env_if_set`, `run_remote`, `run_remote_root`, `run_remote_with_guest_env`, `copy_guest_env_file`, and the `VM_PROVIDER` resolution block.
- [ ] 1.2 Design `deploy/lib/remote.sh` to be sourced, not executed. It must not run any commands at source time; it only defines functions and expects callers to set `VM_PROVIDER`, `VM_INSTANCE_NAME`, `VM_HOST`, `VM_USER`, `VM_DEPLOY_PATH` (or equivalents) before use.
- [ ] 1.3 Parameterise `copy_guest_env_file` so it accepts source path, destination path on guest, and owner — remove the vm-service-specific `VM_DEPLOY_PATH/.env` hardcoding.
- [ ] 1.4 Update `deploy/vm/deploy.sh` to `source` the shared lib from `"$SCRIPT_DIR/../lib/remote.sh"`; delete the moved definitions. Keep `deploy.sh`-specific logic (build, sync, npm install, NordVPN ensure, restart) in place.
- [ ] 1.5 Regression-validate: run `deploy/vm/deploy.sh` end-to-end against the current Multipass dev VM. Confirm vm-service is redeployed and `systemctl status vm-service` is green, exactly as before the refactor.

## 2. WireGuard peer config template (laptop)

- [ ] 2.1 Create `deploy/satellite/wg0.conf.template` — WireGuard peer config with placeholders (`__PRIVATE_KEY__`, `__ADDRESS__`, `__DNS__`, `__PEER_PUBLIC_KEY__`, `__PEER_ENDPOINT__`, `__ALLOWED_IPS__`). Include comments that tell the operator where each value comes from.
- [ ] 2.2 Document the rendered-config path convention (e.g. `deploy/satellite/wg0.conf`, gitignored) and the expected guest-side path (e.g. `/etc/radiobox/wg0.conf`). The laptop-side `setup.sh` transfers the rendered file into place.
- [ ] 2.3 Add `deploy/satellite/wg0.conf` to `.gitignore` so a rendered secret never enters git accidentally.

## 3. On-guest provisioner (`deploy/satellite/provision-guest.sh`)

- [ ] 3.1 Create `deploy/satellite/provision-guest.sh` — the script that runs **on the guest, as root**, and performs the actual mutations. It expects the WireGuard config to already be present at a known path (placed there by `setup.sh` before invocation). It does not depend on anything in `deploy/lib/` (it runs on the guest, not the laptop).
- [ ] 3.2 Step: install WireGuard via `apt-get install -y wireguard wireguard-tools`, guarded by `command -v wg` for idempotency.
- [ ] 3.3 Step: create the `bbc` namespace via `ip netns add bbc`, guarded by `ip netns list | grep -q '^bbc\b'`.
- [ ] 3.4 Step: bring up `wg0` from the rendered config and move it into `bbc` (manual `ip link add wg0 type wireguard; wg setconf wg0 /path; ip link set wg0 netns bbc` pattern, since `wg-quick` manages routes in the namespace it runs in). Guard by `ip netns exec bbc ip link show wg0`.
- [ ] 3.5 Step: inside `bbc`, set the `wg0` address, bring `lo` and `wg0` up, and add the default route via `wg0`. Guarded by route-snapshot checks.
- [ ] 3.6 Step: snapshot the root netns default route before and after; assert the root netns default route has not changed.
- [ ] 3.7 Emit structured log lines (`→ creating bbc namespace`, `✓ skipped (already present)`) so idempotent re-runs are visually obvious in the log.
- [ ] 3.8 Exit non-zero on any unexpected failure; exit 0 on a successful or fully-idempotent run.

## 4. Laptop orchestrator (`deploy/satellite/setup.sh`)

- [ ] 4.1 Create `deploy/satellite/setup.sh`, sourcing `deploy/lib/remote.sh`. Read the same `.env` convention that `deploy/vm/deploy.sh` uses so both scripts target the same guest without a second config file.
- [ ] 4.2 Step: verify a rendered `wg0.conf` exists on the laptop at the expected path; exit non-zero with a clear message referencing the template if absent.
- [ ] 4.3 Step: transfer the rendered `wg0.conf` to the guest at the expected root-owned path (e.g. `/etc/radiobox/wg0.conf`) using `copy_guest_env_file`-style logic with 0600 perms and root ownership.
- [ ] 4.4 Step: transfer `deploy/satellite/provision-guest.sh` to the guest (to `/tmp/radiobox-provision-guest.sh`) and execute it as root via `run_remote_root`, streaming logs back.
- [ ] 4.5 Step: after provisioning returns 0, invoke `deploy/satellite/verify.sh` (laptop-side wrapper from step 5) and exit non-zero if any probe fails.
- [ ] 4.6 Ensure `setup.sh` is safe to re-run from the laptop at any time; re-running on a provisioned host produces only `✓ skipped` log lines from the guest and 0 exit.

## 5. Validation (`deploy/satellite/verify.sh`)

- [ ] 5.1 Create `deploy/satellite/verify.sh` — laptop-side script that sources `deploy/lib/remote.sh` and runs the probes on the guest via `run_remote_root`. Standalone-runnable (no dependency on `setup.sh` state).
- [ ] 5.2 Probe A: `ip netns exec bbc curl -s --max-time 10 https://ifconfig.me/country_code` — assert body is `GB`.
- [ ] 5.3 Probe B: `curl -s --max-time 10 https://ifconfig.me/country_code` in root netns — assert command succeeds; report the value as informational.
- [ ] 5.4 Probe C: derive `<host-lan-ip>` from the root netns default gateway (`ip route show default | awk '{print $3}'`); run `ip netns exec bbc curl -sI --max-time 5 http://<host-lan-ip>`; assert the command fails.
- [ ] 5.5 Probe D: assert `ip netns list` contains `bbc` and `ip netns exec bbc ip link show` lists only `lo` and `wg0`.
- [ ] 5.6 Aggregate probe failures and exit non-zero on any; print a one-line summary per probe showing pass/fail.

## 6. Wire `deploy.sh` to require provisioning

- [ ] 6.1 In `deploy/vm/deploy.sh`, add an early step (after `.env` sanity checks, before `check_vm_runtime`) that invokes `deploy/satellite/verify.sh`.
- [ ] 6.2 If `verify.sh` fails, exit with a message pointing at `deploy/satellite/setup.sh`. Do not auto-provision from `deploy.sh`.
- [ ] 6.3 Regression-validate: on a provisioned VM, `deploy/vm/deploy.sh` succeeds as before with the new verify step in place.

## 7. Idempotency test

- [ ] 7.1 Add `deploy/satellite/tests/idempotency.sh`: invokes `deploy/satellite/setup.sh` twice against the current VM; captures the guest-side log of each run; asserts that the second run contains no `→ creating …` / `→ installing …` / `→ bringing up …` lines, only `✓ skipped` markers.
- [ ] 7.2 Document the manual idempotency-test procedure in `deploy/satellite/README.md` (CI cannot easily spawn netns-capable VMs).

## 8. Operator workflow + documentation

- [ ] 8.1 In `deploy/satellite/README.md`, name `deploy/satellite/` as the canonical deploy directory and document the operator flow: (a) render `wg0.conf.template` → `deploy/satellite/wg0.conf`, (b) `bash deploy/satellite/setup.sh` from the laptop, (c) `bash deploy/satellite/verify.sh` to re-check invariants at any time.
- [ ] 8.2 Document the relationship between `deploy/vm/` and `deploy/satellite/`: `deploy/vm/setup.sh` still bootstraps vm-service runtime on the guest; `deploy/satellite/setup.sh` provisions the netns/VPN foundation; they are independent until slice 10 retires `deploy/vm/`.
- [ ] 8.3 Add a `Rollback` section describing how to remove the `bbc` netns (`sudo ip netns del bbc; sudo apt remove wireguard`) and confirm that vm-service and daily-driver playback are unaffected by a rollback.

## 9. Validation on the existing dev VM

- [ ] 9.1 From the laptop, run `bash deploy/satellite/setup.sh` against the current Multipass Ubuntu 24.04 VM (with a rendered `wg0.conf` supplied by the operator); capture logs for the PR description.
- [ ] 9.2 Run `bash deploy/satellite/verify.sh`; capture passing output.
- [ ] 9.3 Run `deploy/vm/deploy.sh` end-to-end and confirm vm-service is redeployed and `radiobox play radio4` from the laptop still plays (daily-driver invariant preserved).
- [ ] 9.4 Run `deploy/satellite/tests/idempotency.sh`; capture the logs showing the second run is a no-op.

## 10. Spec sync

- [ ] 10.1 After implementation is merged, run the archive workflow to merge the `network-isolation` delta into `openspec/specs/`.
