# Gluetun on Pi: tunnel up, egress UDP/53 + TCP/853 dropped — OpenVPN flapping every ~7s

Status: **resolved** 2026-06-05 by OpenSpec change `gluetun-self-heal-recreate`
(unit-level restart-on-unhealthy shipped: podman `HealthCmd` on `:9999` +
`HealthOnFailure=kill` → recreate; `HEALTH_RESTART_VPN=off` stops the internal 7s
flap; `ExecStartPost` restores the bbc stack). Validated on UTM (induced wedge:
SIGKILL 137 → recreate → UK egress) and the production Pi (verify Probe A/E green).
The underlying Nord-side DNS-port drop on uk2961 is a vendor issue, untouched —
this change makes the symptom self-heal unattended.
Reported: 2026-05-21
Reporter: mazda (via diagnose)

## Recurrence 2026-06-05 (UTM, ~16:31Z) — container restart recovered it

Same flap signature recurred, this time on **UTM** (not the Pi), after the
gluetun container had been up ~22h:

- Tunnel established fine each cycle (`uk2961.nordvpn.com` TCP/443 →
  `84.233.178.20`, `Initialization Sequence Completed`), but gluetun's startup
  healthcheck failed `lookup github.com / cloudflare.com: i/o timeout` and it
  `restarting VPN because it failed to pass the healthcheck` in a loop.
- Surfaced as the deploy step **`Wait for Gluetun health endpoint`** hanging
  (see sibling issue `[[gluetun-deploy-health-wait-fails]]`).
- **Recovery: `systemctl restart radiobox-gluetun`** (a *container* restart, not
  a full host reboot like 2026-05-21). After it: tun0 came up clean, public IP
  `89.18.217.81 (Manchester, UK)`, flap stopped, resolver `/health` →
  `vpn.connected=true, detected_country=GB`. Recovered in <1 min.

**Key new finding for the self-healing epic ([[self-healing-unattended-operation]]):**
gluetun's own `HEALTH_RESTART_VPN=on` restarts only the **OpenVPN process**, which
is *insufficient* — the wedged state survives the VPN restart, so it loops
indefinitely. Only a **container/unit restart** clears it. This is precisely why
gluetun was excluded from `generalise-container-healthchecks` (it has no podman
`HealthCmd` — `podman healthcheck run radiobox-gluetun` returns 125 "no defined
healthcheck"; it uses its internal health server). The real fix is unit-level
**restart-on-unhealthy**: wire systemd to restart the *container* when gluetun's
control-server health reports unhealthy, rather than relying on its internal
VPN-only restart. (Today the route-add-already-exists errors reappeared during the
flap and vanished after the container restart — consistent with the 2026-05-21
note that those are cosmetic, not causal.)

Whether the underlying trigger is again a Nord-side DNS-port drop on uk2961 (as in
2026-05-21) wasn't re-probed this time — recovery was prioritised. If it recurs
without a Nord-side change, escalate per "Suggested next steps" below.

---


## Recovery (2026-05-21T14:45Z, post Pi reboot)

After a Pi reboot the tunnel came up clean:

- Container Up, **0 restarts**.
- `/v1/publicip/ip` → `89.18.217.81 — Manchester, UK, AS136787 PacketHub S.A.`
- DNS works (`github.com → 20.26.156.215` via 127.0.0.1 Unbound → DoT Cloudflare).
- ICMP, TCP/443, UDP/53 all flowing through the tunnel.
- `https://www.bbc.co.uk/sounds` returns **200, no /international redirect** —
  BBC Akamai still accepts this egress as UK.

**No rotation** — egress IP `89.18.217.81` matches the recorded
observed-egress in `[[project_nordvpn_bbc_block]]` exactly (the memory
body calls it "the PacketHub UK egress block"; the header line that says
"AS212238 CDNEXT" refers to the OpenVPN gateway, not the egress). State
is fully consistent with the previously-recorded healthy dedicated IP.

The 12:28Z–14:42Z flap was a transient Nord-side glitch on uk2961
(DNS-port traffic dropped at the egress for ~2h); the reboot cleared it.
Worth noting it happened — if it recurs without a Pi-side change, that's
a signal to escalate to Nord support about the dedicated IP.

---

## Original report (left as-is below for the diagnosis trail)

## What

`radiobox-gluetun` on the Pi is in a tight restart loop. The OpenVPN session itself
connects successfully every cycle (`Initialization Sequence Completed`, peer
`uk2961.nordvpn.com` over TCP/443 → `84.233.178.20`), but gluetun's startup
healthcheck (`dial tcp4: lookup github.com / cloudflare.com`) fails with
`i/o timeout` on every public DNS resolver it tries, so it tears the VPN down
and reconnects. ~1003 restarts so far in the loop.

`/v1/publicip/ip` returns `{"public_ip":""}` because gluetun can't resolve any
hostname to verify egress.

## Onset

- Container has been up 46h (started `2026-05-19 18:50 CEST`).
- First `restarting VPN` log line: **`2026-05-21T12:28:01Z`** — i.e. ~2 hours
  before this report, mid-session, no container or host restart.
- Host journal (`journalctl --since 2026-05-21 12:20 --until 12:35`) shows
  nothing relevant — no network event, no service flap, no deploy.
- Home WAN IP unchanged (host curls `212.51.152.67`).

So the failure is external to the Pi: something flipped at the Nord exit side at
12:28Z UTC.

## Concrete symptoms (from `probe.sh`)

```
container state:    Up 46 hours
restart count:      1003 (over ~2h → ~7s cadence)
control server:     {"status":"running"}, {"public_ip":""}
/etc/resolv.conf:   nameserver 127.0.0.1            # gluetun's internal Unbound
ip route:           tun0 up at 10.100.0.2/21, default via 10.100.0.1 (OK)
OpenVPN config:     /gluetun/openvpn/uk2961.nordvpn.com.tcp.ovpn  (TCP/443)
DNS_UPSTREAM_RESOLVERS=cloudflare, DNS_UPSTREAM_RESOLVER_TYPE=DoT
```

## Hypothesis tests (from inside `radiobox-gluetun` netns)

| Probe                                  | Result                                                  |
|----------------------------------------|---------------------------------------------------------|
| `ping 1.1.1.1` (ICMP)                  | **3/3 OK**, RTT 31–138 ms (jittery)                     |
| `wget https://1.1.1.1` (TCP/443)       | **OK** — 301 to one.one.one.one (then fails on DNS)     |
| `wget https://1.1.1.1:853` (DoT, TCP)  | **timeout**                                             |
| `wget https://8.8.8.8:853` (DoT, TCP)  | **timeout**                                             |
| `nslookup github.com` (UDP/53 → 1.1.1.1) | **timeout** ("no servers could be reached")           |
| Gluetun's own 10-resolver DNS probe    | **all 10 time out** — 1.1.1.1, 1.0.0.1, 8.8.8.8, 8.8.4.4, 9.9.9.9, 149.112.x, 208.67.x.x, 116.202.176.26 |

Pattern: **ICMP + TCP/443 fine; UDP/53 + TCP/853 dropped, regardless of destination IP**.

## Cause (best hypothesis)

NordVPN's dedicated-IP server `uk2961` (the one configured in
`OPENVPN_CUSTOM_CONFIG` for the BBC-unblocking memory
`[[project_nordvpn_bbc_block]]`) appears to have begun **dropping outbound
DNS-port traffic at the egress** at ~12:28Z UTC today, leaving HTTPS/443
and ICMP intact. This is a classic anti-bypass policy on commercial VPN
exits (block competitor DNS so clients are forced to use the VPN's pushed
resolvers), but applied unilaterally here it breaks any client that
configures its own DoT/Do53 upstream.

This is **not** a gluetun, Unbound, Cloudflare, MTU, OpenVPN-config, or
Pi-network issue. None of those flipped at 12:28Z; the symptom matches a
port-policy change on the Nord side. Other UK Nord exits may or may not be
affected.

The `OpenVPN tried to add an IP route which already exists` /
`Linux route add command failed` errors in the log are **benign cosmetic
noise** (the redundant `0.0.0.0/1` + `128.0.0.0/1` split-default that OpenVPN
2.6 logs unconditionally when CAP_NET_ADMIN already added the route). Not
relevant to this incident.

## Live impact

Every sibling container (`resolver`, `bbc-chromium`, `librespot`, `whatsapp`)
shares gluetun's netns and therefore its broken DNS:

- BBC fetches via the resolver/bbc-chromium tier will **fail any cold
  hostname lookup** (`www.bbc.co.uk`, MediaSelector, etc.). Anything already
  cached on a hot TCP connection may still flow.
- Spotify (librespot) — Connect handshake uses DNS; expect drift/reconnect
  failures.
- WhatsApp container — likely cannot reach `web.whatsapp.com`.

Per `[[feedback_bbc_calls_via_gluetun]]`, BBC traffic *must* route via
gluetun, so we cannot bypass this with a host-egress fallback for that path.

## How to reproduce

`bash .scratch/gluetun-tunnel-flapping/probe.sh` from the laptop. It SSHes
to the Pi and dumps container state, OpenVPN restart cadence, gluetun's
DNS-probe failure detail, in-tunnel ICMP/TCP/UDP results, routes, env, and
the time window around onset. Two captured runs are in `probe-run-1.log` /
`probe-run-2.log`.

The loop is fully deterministic: every run shows the same shape, restart
counter just keeps climbing.

## Suggested next steps (in order of cheapness)

1. **Force a different UK Nord exit** to confirm the failure is server-specific.
   Drop a different `uk*.nordvpn.com.tcp.ovpn` into `/gluetun/openvpn/`,
   bounce the container, run the probe. If DNS works on a different
   server, the dedicated-IP `uk2961` is the broken party (then contact
   Nord support — that's their dedicated IP we're paying for).
   Caveat: changing UK exit may re-trigger the Akamai BBC block this
   dedicated IP was procured to escape (`[[project_nordvpn_bbc_block]]`),
   so this is a diagnostic confirmation step only, not a fix.

2. **Turn off gluetun's healthcheck-driven restart while uk2961 is degraded**:
   `HEALTH_RESTART_VPN=off` (currently `on`). The healthcheck will still
   log failures, but the OpenVPN session stops cycling every 7s — TCP/443
   traffic that doesn't need fresh DNS will keep flowing. Buys time
   without fixing DNS.

3. **Pre-bake a hosts file** for the BBC endpoints we care about (resolver
   can ship a `HOSTALIASES` or `/etc/hosts` for `www.bbc.co.uk`,
   `open.live.bbc.co.uk`, etc.). Cheap mitigation that survives Nord
   DNS-port blocks. Brittle to BBC IP changes.

4. **Contact NordVPN support** about the dedicated IP — this is what we
   pay extra for; egress-policy changes shouldn't apply silently.

I'd lean (1) → (2) as the immediate action: diagnostic confirmation, then
stop the flap if confirmation is positive. Not doing any of these yet —
this writeup is purely diagnosis.

## Files in this issue dir

- `README.md` — this report
- `probe.sh` — reproducible feedback loop, SSH-driven, no installs
- `probe-run-1.log` — initial state capture
- `probe-run-2.log` — hypothesis-test capture (ICMP/TCP/UDP/DoT)
- `probe-bbc-impact*.log` — downstream impact probes (curl/wget unavailable
  in sibling containers, so impact inference is by share-netns reasoning)
