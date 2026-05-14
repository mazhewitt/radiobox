# Pi deploy: Gluetun health probe fails after long uptime; reboot cures it

Status: resolved
Reported: 2026-05-13
Resolved: 2026-05-14 (Quadlet ExecStartPre wipes the stale netns bind on every gluetun start)
Reporter: mazda (surfaced by `make update-pi` during weather-skill §7.2)

## What

`make update-pi` (and the bootstrap target) aborts with:

```
fatal: [radiobox-pi]: FAILED! => {"attempts": 60, "changed": false,
  "cmd": "podman exec radiobox-gluetun wget -qO- --timeout=5
          http://127.0.0.1:9999/ >/dev/null",
  "rc": 8, ...}
```

The probe is at
[`deploy/ansible/roles/service_lifecycle/tasks/main.yml:71`](../../deploy/ansible/roles/service_lifecycle/tasks/main.yml#L71).
It targets port **9999** inside the Gluetun container.

But Gluetun's actual health control API is on port **8000** at
`/v1/openvpn/status`. Probing that returns:

```
{"status":"running"}
```

— while `:9999` returns rc 8 (HTTP server error). The :9999 port is
Gluetun's HTTP proxy endpoint (HTTPProxy=on / Shadowsocks), not a
health endpoint; it doesn't speak the wget-friendly shape ansible
expects.

OpenVPN logs confirm the tunnel IS up:

```
2026-05-13T10:58:25Z INFO [openvpn] [uk2961.nordvpn.com] Peer
Connection Initiated with [AF_INET]84.233.178.20:443
2026-05-13T10:58:25Z INFO [openvpn] Initialization Sequence Completed
```

So the symptom is "deploy reports failure even though Gluetun is
healthy and routing UK traffic".

## Why this matters

The playbook's service-lifecycle phase runs in dependency order:
Gluetun first, then BBC netns binding, then SOCKS proxy, then
Chromium, then resolver, then Piper, then wakeword, then
orchestrator. The Gluetun gate failing means everything downstream
doesn't run during this deploy iteration.

**On a real failure scenario**, the orchestrator wouldn't be
restarted onto the new image and the deploy would be a no-op. We
got away with it on the §7.2 weather deploy *only* because the
playbook had already restarted the orchestrator before the Gluetun
gate fired (`Up 3 minutes` on the new commit-tagged image vs
`Up 21 hours` on Gluetun's unchanged image) — but that ordering
isn't guaranteed by the playbook.

If a future deploy needs Gluetun to actually be restarted (config
change, image bump), the playbook will spin forever and the deploy
will look broken even though the VPN is fine.

## Revised diagnosis (2026-05-14)

The original "wrong port" theory below is **incorrect**. Investigation
during triage:

- `:9999` is Gluetun's **built-in healthcheck server** (`HEALTH_SERVER_ADDRESS`
  default), not the HTTP proxy. It returns 200 when Gluetun's internal
  probe (default `HEALTH_TARGET_ADDRESS=cloudflare.com:443`) succeeds,
  non-2xx otherwise.
- `:8000` is the OpenVPN *control API*. It reports the OpenVPN process
  state, **not** whether traffic actually flows. Switching the probe
  there would weaken the gate, not fix the bug.
- Image is `ghcr.io/qdm12/gluetun:v3.41.1`; no `HEALTH_*` overrides set.
  Pi and UTM use the same OpenVPN config (`uk2961.nordvpn.com.tcp.ovpn`).

**This has only been seen once (n=1) and a reboot always cures it.**
Symptom shape matches stale kernel networking state, not a config bug.
Most likely suspect: the `bbc` netns at `/var/run/netns/bbc` persists
across Gluetun container restarts (the Quadlet's `ExecStartPre` only
creates the file if missing; it never tears down). Stale `tun0`,
routes, or iptables rules inside the netns could leave Gluetun's
healthcheck probe unable to reach `cloudflare.com:443` even though
OpenVPN comes up cleanly and real BBC traffic works. Reboot wipes
`/var/run/netns/` so the next start is clean.

This also explains the UTM/Pi divergence noted below: UTM was freshly
cycled; Pi's Gluetun was `Up 21 hours` on the unchanged image when the
failure fired — long enough to accumulate stale state.

## Why we're not fixing it now

- n=1, mitigation is known (reboot).
- A speculative netns-teardown patch in the Quadlet's `ExecStartPre`
  is exactly the kind of code that quietly breaks the next deploy in
  a new way.
- The probe at `:9999` is semantically correct (strong "traffic
  flows" gate). Weakening it to `:8000` would silence this signal,
  not solve it.

## Resolution (2026-05-14, UTM recurrence)

Reproduced during a UTM deploy: gluetun was `Up 23h` on UTM when
`make deploy-utm` ran. Same symptoms as the Pi report:

- ansible probe (60 × 5 s = 5 min) at `:9999` failed
- gluetun logs showed `OpenVPN tried to add an IP route which already
  exists` then `dial tcp4: lookup cloudflare.com: i/o timeout` on the
  internal healthcheck — stale tunnel state confirmed
- gluetun's own internal VPN-restart loop *did* eventually self-heal
  (took ~5–7 min), but only after the ansible gate gave up

Confirmed root cause: `bind-bbc-netns.sh` pins the gluetun container's
network namespace at `/var/run/netns/bbc` (so other services can
`ip netns exec bbc`). The pin survives `podman rm -f radiobox-gluetun`,
keeping the old netns alive across container recreations. When the new
container starts, the bind-mount carries the stale tun0 routes from the
prior tunnel into the new openvpn process — which then can't add its
own routes ("already exists") and fails the internal healthcheck until
many internal-VPN restart cycles flush the state.

Fix landed in
[radiobox-gluetun.container.j2](../../deploy/ansible/roles/quadlet_install/templates/radiobox-gluetun.container.j2)
and the mirrored
[deploy/satellite/quadlets/radiobox-gluetun.container](../../deploy/satellite/quadlets/radiobox-gluetun.container):
the `ExecStartPre` placeholder-creation step now always unmounts (with
`umount -l` fallback for busy mounts) and recreates the placeholder
file before gluetun starts. The downstream `bind-bbc-netns.service` is
`BindsTo=radiobox-gluetun.service`, so it re-attaches the netns to the
new container's pid post-start — the rebind path was already there;
the missing piece was the teardown.

Verified on UTM (2026-05-14): the next `make deploy-utm` ran clean
(`failed=0`), gluetun came up in ~19 s with no internal restart loop,
all 5 services green.

## Diagnostic snapshot captured at recurrence

```
- ip netns exec bbc ip route — showed 0.0.0.0/1 and 128.0.0.0/1 via
  tun0 10.100.0.1 (i.e. the default-route-replacement pair pointing
  through the tunnel — typical openvpn behaviour, not stale by itself)
- ip netns exec bbc iptables-save — clean, no stale rules
- wget :9999/ from inside gluetun — initially HTTP 500 (internal probe
  failing), then rc=0 (healthy) after self-recovery
- nslookup cloudflare.com from inside gluetun — worked once recovered
  (failed during the i/o-timeout window per journalctl)
- ip netns exec bbc ip addr — showed tun0 up at 10.100.0.2/21
```

The "snapshot showed clean state" was a side-effect of running it AFTER
gluetun's internal self-recovery completed (the journal logs caught the
broken interval; the snapshot caught the recovered interval). The
ExecStartPre teardown skips the recovery window entirely.

## Diagnostic snapshot to capture when it next recurs

Before rebooting, capture the netns state so we can confirm or refute
the stale-state hypothesis:

```sh
ssh radiobox-pi sudo ip netns exec bbc ip addr
ssh radiobox-pi sudo ip netns exec bbc ip route
ssh radiobox-pi sudo ip netns exec bbc iptables-save
ssh radiobox-pi podman exec radiobox-gluetun wget -qO- http://127.0.0.1:9999/ ; echo "rc=$?"
ssh radiobox-pi podman exec radiobox-gluetun wget -qO- http://127.0.0.1:8000/v1/openvpn/status
ssh radiobox-pi podman exec radiobox-gluetun nslookup cloudflare.com
ssh radiobox-pi journalctl -u radiobox-gluetun --since '-10min' --no-pager
ssh radiobox-pi systemctl status radiobox-gluetun radiobox-bbc-netns
```

If the netns shows a dead `tun0`, duplicate routes, or iptables rules
referencing a torn-down interface — stale-state confirmed, and the
fix lives in the Quadlet's lifecycle (recreate the netns, or have
`radiobox-bbc-netns.service` rebind it). If the netns looks clean but
the healthcheck still 5xxs, the hypothesis is wrong and we look
elsewhere (DNS inside the netns, conntrack table corruption, etc.).

---

## Original "wrong port" theory (kept for context; superseded)

Two reasonable paths were originally proposed:

### 1. Switch the probe to the control API

Change `service_lifecycle/tasks/main.yml:71`:

```yaml
- name: Wait for Gluetun health endpoint
  ansible.builtin.command: >-
    podman exec radiobox-gluetun
    wget -qO- --timeout=5 http://127.0.0.1:8000/v1/openvpn/status
```

Then parse for `"status":"running"`.

### 2. Use Gluetun's built-in healthcheck

Gluetun has a `HEALTH_TARGET_ADDRESS` env var that makes the
container's `health` field reflect VPN-up. Then the ansible probe
becomes a podman inspect of `.State.Health.Status`.

Both rejected: `:8000` weakens the gate, and the env var is already
the mechanism behind `:9999` (which we keep).

## Acceptance (if promoted after recurrence)

- Diagnostic snapshot captured at failure time confirms or refutes
  the stale-netns hypothesis.
- `make update-pi` runs to completion without the Gluetun gate
  failing in the steady-state case, **after** a long-running Pi
  (≥24h Gluetun uptime) — not just on a fresh boot.
- `make test-from-scratch-deployment` against a fresh Lima VM still
  passes (covers the bootstrap path that this probe sits inside).

## Related

- Weather skill §7.2: [openspec/changes/2026-05-13-weather-skill/tasks.md](../../openspec/changes/2026-05-13-weather-skill/tasks.md)
- NordVPN UK dedicated-IP setup: [`project_nordvpn_bbc_block`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_nordvpn_bbc_block.md)
- Pi deploy target details: [`reference_pi_ssh_target`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/reference_pi_ssh_target.md)
