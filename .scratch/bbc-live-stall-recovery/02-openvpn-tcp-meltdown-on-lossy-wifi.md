# gluetun runs OpenVPN over TCP, which turns a few seconds of Wi-Fi loss into a BBC stall

Status: deferred (decided 2026-09-23, Maz — park until the Wi-Fi fix has settled, then re-check whether stalls persist) — was: needs-triage (likely ready-for-human: needs a download from the Nord account plus a prod deploy)
Reported: 2026-09-23
Reporter: Claude (from the 2026-09-23 Radio 4 incident, see README)

## What

`gluetun.env.j2` uses `VPN_TYPE=openvpn` with
`gluetun_openvpn_config_filename: "uk2961.nordvpn.com.tcp.ovpn"` (both
`group_vars/pi.yml:85` and `laptop_vms.yml:37`). gluetun logs
`TCPv4_CLIENT link remote: [AF_INET]84.233.178.20:443`.

That puts **TCP inside TCP**: mpv's HLS fetch over TCP, tunnelled through an
OpenVPN TCP link. When the outer link loses packets, both layers' retransmit
timers back off at once, and a short loss burst becomes a multi-second stall.
That is what happened on 2026-09-23 at 18:47: BBC traffic through the tunnel
stalled for about 40 s, while WhatsApp, going straight out over the same Wi-Fi,
carried on normally. gluetun logged nothing because the tunnel never
dropped. It only stalled.

## Why it's TCP

5ab8acae ("change to openvpn to use dedicated IP", 2026-05-05) moved from
WireGuard to OpenVPN to use Nord's **dedicated IP** server `uk2961`, and took the
`.tcp.ovpn` profile. No recorded reason for TCP over UDP was found. It looks
like it was simply the file that got picked.

## Proposal

- Switch to the **UDP** profile of the same dedicated server
  (`uk2961.nordvpn.com.udp.ovpn`, from the Nord dedicated-IP config download).
  That's a value change in group_vars plus a new file under
  `roles/env_rendering/files/`, which `update.yml` re-applies, so no
  `test-from-scratch-deployment` is needed.
- Before committing, check that UDP 1194 outbound is allowed on the Pi's VLAN
  (UniFi policies are per-VLAN, see memory `nord-vpn-outage-diagnosis`).
- Only if dedicated IP is supported over NordLynx/WireGuard: that would
  tolerate loss better still. Unverified; check the Nord account before assuming it.
- Prove it on the Fusion VM first (`make deploy-vm`, then `make test-all`), then
  deploy to the Pi from a clean workspace.

## How to tell it worked

After the switch, compare `resolver.mpv.respawn reason:stall` counts and
`vpn readiness reason:check_timeout` counts per day in the span archive or
Loki against the pre-switch baseline. The Wi-Fi fix is going in at the same
time, so the two changes will be confounded. If possible, ship them a few days
apart.

## Comments


- 2026-09-23 (Maz, via Claude, batch triage): **parked.** Maz is fixing the Pi Wi-Fi physically (wine rack). Let that settle, then compare `resolver.mpv.respawn reason:stall` and `check_timeout` rates. Pick this up again only if stalls continue. Parking also avoids confounding the two changes.
