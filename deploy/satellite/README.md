# deploy/satellite

Canonical deploy directory for the `bbc` network-isolation foundation. Run the laptop-side entrypoint from the repo root:

```bash
bash deploy/satellite/setup.sh
```

This slice provisions the guest so `/var/run/netns/bbc` is backed by a Gluetun container that owns the UK-routed VPN session. Re-run checks at any time with:

```bash
bash deploy/satellite/verify.sh
```

The target architecture is described in [DESIGN.md](../../DESIGN.md) under `Network isolation`.

## Operator flow

1. Fill in `vm-service/.env` from `vm-service/.env.example`.
2. Supply a real `NORDVPN_ACCESS_TOKEN`.
3. Keep `NORDVPN_CONNECT_GROUP=uk` unless you need a different CLI target.
4. Keep `GLUETUN_VPN_COUNTRIES=United Kingdom`.
5. Keep `GLUETUN_FIREWALL=on`.
6. Run `bash deploy/satellite/setup.sh` from the laptop.
7. Re-run `bash deploy/satellite/verify.sh` after any guest restart, VPN change, or provisioning retry.

`deploy/vm/` remains in place until slice 10. It continues to own vm-service provisioning and deployment; `deploy/satellite/` now owns the network-isolation foundation that vm-service depends on.

## Env keys

The laptop-side source of truth remains `vm-service/.env`.

Required for Gluetun-based provisioning:

- `NORDVPN_ACCESS_TOKEN`: used on the guest to log in to NordVPN and derive a live NordLynx WireGuard config for Gluetun.
- `NORDVPN_CONNECT_GROUP=uk`: CLI target used to establish the temporary NordLynx session before Gluetun takes over.
- `GLUETUN_VPN_COUNTRIES=United Kingdom`: pins the Gluetun container to UK egress.
- `GLUETUN_FIREWALL=on`: leaves Gluetun's in-container kill-switch enabled.

`GLUETUN_WIREGUARD_PRIVATE_KEY` is no longer required for this flow.

Existing VM targeting keys are reused unchanged:

- `VM_PROVIDER`
- `VM_INSTANCE_NAME`
- `VM_HOST`
- `VM_USER`
- `VM_DEPLOY_PATH`

Optional runtime credentials that stay in the same env file:

- `BBC_ID_EMAIL`
- `BBC_ID_PASSWORD`
- `CHROMIUM_BINARY`
- `VM_SERVICE_URL`

## Laptop-side configuration

The guest bridge keeps the existing LocalMpv SOCKS endpoint unchanged from the laptop's perspective.

1. Start the guest-side bridge with `bash deploy/satellite/setup.sh`.
2. Open the SSH local forward from the laptop:

```bash
ssh -L 1080:localhost:1080 -N "$VM_USER@$VM_HOST"
```

3. Leave `SOCKS_PROXY=socks5://localhost:1080` unchanged for LocalMpv and Tier 2 probes.

This replaces the older `ssh -D 1080 -N ...` operator step. The forwarded port now lands on the guest root loopback relay, which forwards the connection into the `bbc` namespace's `microsocks` service on `127.0.0.1:1080`.

## Notes

- `deploy/satellite/setup.sh` is intended to be safe to re-run on an already-provisioned guest.
- `deploy/satellite/verify.sh` is the standalone health check and should be the first thing to run when debugging guest network isolation.
- If anything BBC-facing needs a UK IP during validation, ensure the guest can still reach NordVPN and that the VM-side environment points at the correct target.

## Manual idempotency check

CI does not currently provide a netns-capable, container-capable VM target for this slice, so re-run safety stays manual.

From the repo root on the laptop:

```bash
bash deploy/satellite/tests/idempotency.sh
```

The helper runs `deploy/satellite/setup.sh` twice and expects the second guest-side pass to contain only `✓ skipped` markers, with no mutating guest log lines such as `→ installing`, `→ starting`, or `→ binding`.