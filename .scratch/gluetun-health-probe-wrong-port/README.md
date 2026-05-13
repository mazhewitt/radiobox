# Pi deploy: Gluetun health probe targets wrong port; deploy aborts after orchestrator restart

Status: needs-triage
Reported: 2026-05-13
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

## Suggested fix

Two reasonable paths:

### 1. Switch the probe to the control API

Change `service_lifecycle/tasks/main.yml:71`:

```yaml
- name: Wait for Gluetun health endpoint
  ansible.builtin.command: >-
    podman exec radiobox-gluetun
    wget -qO- --timeout=5 http://127.0.0.1:8000/v1/openvpn/status
```

Then parse for `"status":"running"`. This is what UTM probably uses
in practice (the same playbook ran clean against UTM minutes
earlier).

### 2. Use Gluetun's built-in healthcheck

Gluetun has a `HEALTH_TARGET_ADDRESS` env var that makes the
container's `health` field reflect VPN-up. Then the ansible probe
becomes a podman inspect of `.State.Health.Status`. More portable
across Gluetun version bumps.

Either way, drop the :9999 port from the probe.

## Verify against UTM behaviour

UTM ran the same playbook 90 minutes earlier without this failure.
Worth checking whether UTM's Gluetun is configured differently, or
whether UTM's :9999 actually serves something (different env
vars / volume mounts).

## Acceptance (when promoted)

- `make update-pi` runs to completion without the Gluetun gate
  failing in the steady-state case.
- `make test-from-scratch-deployment` against a fresh Lima VM still
  passes (covers the bootstrap path that this probe sits inside).

## Related

- Weather skill §7.2: [openspec/changes/2026-05-13-weather-skill/tasks.md](../../openspec/changes/2026-05-13-weather-skill/tasks.md)
- NordVPN UK dedicated-IP setup: [`project_nordvpn_bbc_block`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_nordvpn_bbc_block.md)
- Pi deploy target details: [`reference_pi_ssh_target`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/reference_pi_ssh_target.md)
