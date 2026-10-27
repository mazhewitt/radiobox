# Kitchen lights: Shelly relays answer 401 since the 2026-07-23 password rollout

Status: ready-for-agent
Priority: high (the kitchen zone has been dead for three months; every command answers "kitchen lights aren't responding")
Reported: 2026-10-27
Reporter: Claude (14-day Pi log review with Maz)

## What happened

WhatsApp "Turn the kitchen lights off", 2026-10-20 11:03 UTC (Pi, Loki):

```
WARN control_lights::dispatch: zone command failed for device zone="kitchen" device="192.168.2.38#0" reason="http 401"
WARN control_lights::dispatch: zone command failed for device zone="kitchen" device="192.168.2.197#0" reason="http 401"
INFO control_lights::dispatch: lights tts spoken zone="kitchen" text="kitchen lights aren't responding"
```

No kitchen command has succeeded in the 60 days Loki holds. Hue zones are fine
(balcony / over dining table succeed in the same window).

## Cause

On 2026-07-23 the home-network security pass (mazdas-notes project) put a
login on all five Shelly relays. Both kitchen relays are Gen1 `SHSW-1`
(fw v1.14.0) and now report `"auth":true` on the unauthenticated `/shelly`
endpoint; `/relay/0` returns `401 Unauthorized` without credentials
(reproduced from the Pi 2026-10-27).

`crates/radiobox-orchestrator/src/skills/control_lights/shelly.rs`
(`ShellyDevice::url` + the zone fan-out) sends a bare
`GET /relay/<ch>?turn=on|off` with no `Authorization` header, and nothing in
`lights.yaml` / the env carries credentials.

Re-opening the relays is NOT the fix — the auth was a deliberate hardening.

## Fix

Gen1 Shelly login is HTTP **Basic** auth (Gen2 uses digest — out of scope;
no Gen2 relay is in a radiobox zone).

1. Orchestrator: optional Shelly credentials from env
   `RADIOBOX_SHELLY_USERNAME` / `RADIOBOX_SHELLY_PASSWORD` (follow how
   `config.rs` reads the other lights settings). When both are set, every
   Shelly relay request carries Basic auth; when unset, behaviour is
   unchanged (no header). One credential pair for all relays — the rollout set
   the same login on every device. Never log the password (no `Debug` derive
   leaking it on the config struct).
2. A relay still answering 401 *with* credentials should be distinguishable in
   the WARN (e.g. `reason="http 401 (auth rejected)"` vs no credentials
   configured) so the next lockout is diagnosable from Loki alone.
3. Ansible: render the two env vars into `orchestrator.env.j2` from SOPS vars
   `shelly_username` / `shelly_password` (precedent:
   `gluetun.env.j2` renders `nordvpn_openvpn_password`), guarded so an absent
   SOPS value renders nothing and the deploy never fails. The env file is
   already mode 0640.

## Tests

- wiremock relay that requires Basic auth: with credentials configured the
  zone succeeds and the request carries the right `Authorization` header;
  without credentials it fails with the 401 reason (current behaviour pinned).
- Config parsing: both vars set → credentials; neither/only one → none (and a
  WARN for the half-configured case).
- `deploy/_lib/tests` (or the existing env-render tests): the rendered env
  contains the vars when the SOPS values are defined and omits them otherwise.

## Human step after landing (not loop-able)

Add `shelly_username` / `shelly_password` to
`deploy/ansible/inventory/group_vars/pi.sops.yml` (`sops` edit — the values
are in the mazdas-notes home-network record), then deploy to the Pi from a
clean workspace and say "turn the kitchen lights on".
