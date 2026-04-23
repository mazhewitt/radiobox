## Why

The target state (DESIGN.md) puts BBC-touching code — resolver, browser, mpv, WireGuard — inside a `bbc` network namespace whose only route is `wg0`, while orchestrator/TTS/wake-word/mDNS stay in root netns with LAN access. Today the dev VM is still single-netns with the VPN as its default route, which couples every service to the UK tunnel and has no structural guarantee that BBC code can't leak around the VPN.

Slice 2 introduces the two-namespace shape on the dev VM and ships `deploy/setup.sh` v1 as the idempotent provisioning script — the reshape that every subsequent slice (browser-into-bbc, containerisation, resolver, mpv) depends on. No services move in this slice; the foundation is validated on its own so later slices can build on a stable, testable base.

## What Changes

- Add `deploy/satellite/setup.sh` v1 — laptop-run orchestrator (same shape as `deploy/vm/deploy.sh`) that provisions a Ubuntu ARM guest over multipass/ssh transport to:
  - install WireGuard,
  - create the `bbc` network namespace with `wg0` as its only route,
  - leave the root netns with the existing LAN default route,
  - re-run cleanly (no-op on a provisioned host).
- Extract the reusable transport/env helpers currently embedded in `deploy/vm/deploy.sh` (`run_remote`, `run_remote_root`, `run_remote_with_guest_env`, `copy_guest_env_file`, `read_env_value`, `log`, `die`, `VM_PROVIDER` detection) into a shared `deploy/lib/` library that both `deploy/vm/deploy.sh` and `deploy/satellite/setup.sh` source. Behaviour of `deploy/vm/deploy.sh` is unchanged.
- Wire `deploy/vm/deploy.sh` to invoke `deploy/satellite/verify.sh` as a prerequisite check at the start of a deploy, failing loudly (pointing at `deploy/satellite/setup.sh`) if the `bbc` netns is missing. Deploy does not silently provision in this slice.
- Add a WireGuard peer config template under `deploy/satellite/` (operator-supplied values filled in out-of-band).
- Make `deploy/satellite/` the canonical deploy directory going forward. `deploy/vm/` stays in place until slice 10 retires it; nothing in it moves or is deleted this slice (only the internal refactor to `source` the shared lib).
- Add a scripted validation suite (`deploy/satellite/verify.sh`, invoked by `setup.sh` at the end and standalone thereafter) that asserts:
  - `ip netns exec bbc curl -sI https://ifconfig.me` returns a UK-geolocated IP,
  - `curl -sI https://ifconfig.me` (root netns) returns the home/LAN-exit IP,
  - `ip netns exec bbc curl` against a LAN address fails (no LAN route inside `bbc`).
- vm-service continues to run exactly as today — still single-netns-style from its own perspective (runs in root netns, not in `bbc`). Slice 3 is what moves Chromium into `bbc`.

## Capabilities

### New Capabilities

- `network-isolation`: The host provides a `bbc` network namespace whose sole route is the WireGuard `wg0` interface to a UK exit, alongside the default root netns that holds the LAN default route. The namespace is created and validated by `deploy/setup.sh`; services that need UK-routed, LAN-blind network access are expected to run (in later slices) inside `bbc`.

### Modified Capabilities

- None. No existing spec's requirements change in this slice — vm-service behaviour is unchanged, and no playback/resolution requirement is affected.

## Impact

- New files: `deploy/satellite/setup.sh`, `deploy/satellite/verify.sh`, `deploy/satellite/provision-guest.sh` (or inlined here-doc), `deploy/satellite/wg0.conf.template`, `deploy/satellite/README.md`, `deploy/lib/remote.sh` (extracted transport helpers).
- `deploy/vm/deploy.sh` refactored to `source deploy/lib/remote.sh` instead of defining transport helpers inline; behaviour unchanged. A new prerequisite check invokes `deploy/satellite/verify.sh` at the start.
- `deploy/vm/setup.sh` (the existing on-guest vm-service bootstrap) untouched — still runs on the VM to install Node/Chromium/NordVPN.
- Dev VM operational surface: operator must supply a WireGuard peer config (template rendered into a known path) before running `setup.sh`. The script fails clearly and idempotently if it is missing.
- No changes to Rust crates or vm-service code. No existing spec's requirements change; the new `network-isolation` capability is added.
- Daily-driver path (`radiobox play radio4` via `LocalMpv`) is unaffected this slice.
