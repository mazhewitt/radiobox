# Re-pairing / rotating the Hue app_key

The orchestrator authenticates to the Hue Bridge with a minted `app_key`.
This runbook covers **rotating** that key — after a Bridge factory reset, a
key revocation, or a Bridge replacement — so the new key lands in the
SOPS-encrypted inventory and reaches the Pi on the next deploy with no
manual `scp`.

For the very first pairing on a fresh bridge, see
[`hue-pairing.md`](hue-pairing.md). For enumerating the bridge's room/zone
names when adding zones, run `make list-hue-zones`.

## How the app_key reaches the Pi

The encrypted values `hue_app_key` and `hue_bridge_ip` live in the
group's SOPS file (`deploy/ansible/inventory/group_vars/pi.sops.yml` for the
Pi). On deploy, Ansible renders them to
`/var/lib/radiobox/hue/hue-app-key.json` (mode `0640`, root-owned). When the
values are absent the deploy is a no-op for the key and leaves any existing
on-host file untouched — so a deploy never fails for a missing Hue key.

## Rotate the key

From the repo root, with `sops` and `jq` installed and your SOPS decryption
key available:

```bash
make rotate-hue                 # default group: pi
# or, for the Fusion dev VM group:
HUE_SOPS_GROUP=laptop_vms make rotate-hue
```

The flow:

1. Runs the pairing tool — **press the physical link button on the Bridge**
   within the 30-second countdown. (Pass `ARGS="--bridge <ip>"` if discovery
   can't find the bridge.)
2. Reads the freshly minted `app_key` + `bridge_ip` from `./hue-app-key.json`.
3. Prompts for confirmation before overwriting the stored secret.
4. Runs `sops set` to update `hue_app_key` and `hue_bridge_ip` in the
   group's `*.sops.yml`.

Then redeploy to push the new key:

```bash
make deploy-pi      # or: make deploy-vm
```

An env-only change like this re-renders the app_key file every deploy; no
from-scratch bootstrap is needed.

## Manual fallback (no `make rotate-hue`)

If you need to update the secret by hand:

```bash
# 1. Pair and capture the new values.
make pair-hue
APP_KEY=$(jq -r .app_key ./hue-app-key.json)
BRIDGE_IP=$(jq -r .bridge_ip ./hue-app-key.json)

# 2. Set them in the encrypted inventory.
sops set deploy/ansible/inventory/group_vars/pi.sops.yml '["hue_app_key"]'   "\"$APP_KEY\""
sops set deploy/ansible/inventory/group_vars/pi.sops.yml '["hue_bridge_ip"]' "\"$BRIDGE_IP\""

# 3. Redeploy.
make deploy-pi
```

## Recovery: revoked key while running

A revoked/invalid app_key makes the bridge answer `4xx` during discovery —
this is treated as **fatal** at boot (the orchestrator refuses to start on a
known-bad credential rather than silently running on stale UUIDs). Rotate
the key with the steps above and redeploy.

By contrast, a Bridge that is merely **unreachable** at boot (power/network
blip) is **not** fatal: the orchestrator boots with the Hue zones registered
but inactive, binds its listener, and re-attempts discovery on a schedule —
the zones activate automatically when the Bridge returns, no restart needed.

## See also

- First-time pairing: [`hue-pairing.md`](hue-pairing.md)
- `light-control` capability spec: `openspec/specs/light-control/spec.md`
- `pi-deployment` capability spec: `openspec/specs/pi-deployment/spec.md`
