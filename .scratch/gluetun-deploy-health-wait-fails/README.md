# Gluetun deploy health-wait fails; stale netns route wedges the VPN

Status: **resolved** 2026-06-05 by OpenSpec change `gluetun-self-heal-recreate`.
The deploy gate now recreate-then-retries on a timeout and treats a still-degraded
gluetun as a WARNING (not `failed=1`), so a route-wedge no longer aborts an
otherwise-good deploy. Runtime `HealthOnFailure=kill` → recreate (a full netns
rebuild via `ExecStartPre`) clears the route-to-server wedge without a reboot.
Validated on UTM (4.4: blackholed endpoint → gate warned, `failed=0`) and the
production Pi (deploy `failed=0`, verify clean).

Reported: 2026-06-04 · Reporter: mazda (surfaced during the `tee-48k` deploy,
openspec change `xvf3800-48khz-audio-profile` — independent of that change)

## Symptom

`make update-pi` / `make deploy-pi` fails with a single failed task:

```
TASK [service_lifecycle : Wait for Gluetun health endpoint]
fatal: [radiobox-pi]: FAILED! => {"attempts": 60, "changed": false,
  "cmd": "podman exec radiobox-gluetun wget -qO- --timeout=5 http://127.0.0.1:9999/ >/dev/null",
  "msg": "non-zero return code", "rc": 8}
PLAY RECAP ... failed=1
```

Everything else in the deploy succeeds (env, quadlets, audio stack, AEC baseline
all applied) — only the Gluetun health gate fails.

## Root cause (confirmed) — a wedged container route, NOT the VPN server

The deploy's `service_lifecycle` restarts `radiobox-gluetun`, then polls its
health endpoint (`127.0.0.1:9999`) for 60 attempts. The restart raced gluetun's
own firewall/route setup and left it wedged:

1. First reconnect reached `openvpn ... Initialization Sequence Completed` but
   logged `Linux route add command failed: external program exited with error
   status: 2` — gluetun could not install the route to the VPN endpoint, so the
   egress health check returned rc=8.
2. It then looped, `openvpn: TCP: connect to [AF_INET]84.233.178.20:443 failed:
   Host is unreachable` → `SIGUSR1 ... process restarting`, every ~5 min.

**The server is fine.** From the Pi **host** (outside gluetun), the same endpoint
`84.233.178.20:443` (NordVPN `uk2961`, OpenVPN-TCP) is reachable: `ping` 135 ms /
0% loss, TCP connect to 443 succeeds; general internet OK (curl 1.1.1.1 → 301).
Only **inside** the killswitched gluetun netns is it `Host is unreachable` —
because the route-add above failed, so the container has no path to the server
(EHOSTUNREACH). A plain `systemctl restart radiobox-gluetun` did **not** clear it
— the stale route/netns state survives a restart. (Gluetun was healthy earlier
the same day; the `tee-16k` `verify-pi` passed BBC probes A/R2/R3,
X-Ip_is_uk_combined=yes — so this was induced by the restart, not a server
outage. See `[[project_nordvpn_bbc_block]]`.)

## Resolution of the acute outage

A full `sudo systemctl reboot` cleared it: on boot gluetun came back **HEALTHY**
with a clean netns/route setup, the whole stack auto-started (audio on
tee-48k/48k, BBC path restored). This confirms the diagnosis (stale route state,
not the server). The reboot is the blunt fix; the lighter, untested candidate is
`podman rm -f radiobox-gluetun` + bounce `radiobox-bbc-netns` to rebuild the
netns/firewall from scratch without a full reboot.

## Impact

- **BBC content only** (UK egress via the bbc netns). The wake loop, Spotify
  (librespot), Piper TTS, and local audio are unaffected.
- Turns a gluetun route/warmup hiccup into a **hard deploy failure**
  (`failed=1`) even though the rest of the stack deployed fine.

## Related recurrence 2026-06-05 (UTM) — different sub-mode, restart sufficed

The same deploy gate (`Wait for Gluetun health endpoint`) hung again on **UTM**
(22h gluetun uptime), but it was a **different sub-mode** than this Pi issue:
- This issue (Pi 2026-06-04): `Host is unreachable` — gluetun couldn't reach the
  VPN *server* from inside its netns (route-to-server wedged); a plain restart did
  **not** clear it, only reboot/recreate did.
- 2026-06-05 (UTM): the tunnel **was up** (`Initialization Sequence Completed`,
  reached the server) but DNS-through-tunnel failed (`lookup github.com: i/o
  timeout`) and gluetun flapped — the signature of `[[gluetun-tunnel-flapping]]`,
  where it now lives. There a plain **`systemctl restart radiobox-gluetun` DID
  recover it** (clean tun0, UK IP, flap stopped).

Takeaway for the self-heal follow-up below: the recovery action is sub-mode-
dependent — a container restart fixes the tunnel-up/DNS-wedged flap, but the
route-to-server-wedged case needs a full recreate. A robust self-heal handler
should recreate (not just restart) to cover both.

## The real follow-up: deploy/restart robustness

The acute outage is resolved, but the failure mode will recur on the next deploy
that restarts gluetun into a route conflict. Two angles:

- **Self-heal the wedged state.** A plain restart doesn't fix it (stale route
  survives). The deploy/handler should detect the wedged-route state (health
  rc=8 + `route add ... status 2` in logs) and **recreate** the container
  (`podman rm -f` + start) / bounce `radiobox-bbc-netns`, not just restart-and-
  fail. Worth understanding *why* the route-add hits status 2 on restart (route
  already present in the netns from the prior instance?) and whether gluetun
  needs a route cleanup between restarts.
- **Don't let a VPN hiccup hard-fail an otherwise-good deploy.** `verify.sh`
  already has warmup-aware handling (`gluetun_recently_activated` + a 60s warmup
  window); the deploy-time `service_lifecycle` health-wait has no equivalent
  grace. Consider warn-not-fail, a longer window, or a recreate-then-retry.

(The `--cipher AES-256-CBC` deprecation warning in the logs is noise — OpenVPN
ignores it for negotiation — not related.)

## Repro

Run a deploy (or `systemctl restart radiobox-gluetun`) that restarts gluetun
into the route-add `status 2` condition; the container can't reach the VPN
server from inside its netns, the health-wait times out, and the deploy reports
`failed=1`. A plain restart does not recover it; a reboot (or container recreate)
does.
