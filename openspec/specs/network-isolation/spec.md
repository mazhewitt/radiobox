# network-isolation

## Purpose
Describe the network-isolation capability for provisioning a `bbc` network namespace backed by Gluetun, preserving direct LAN access in the root namespace while routing BBC-sensitive traffic through a UK VPN path.

## Requirements

### Requirement: Provisioning yields a `bbc` named netns backed by a Gluetun container
The canonical deployment automation (`ansible-playbook deploy/ansible/bootstrap.yml` and `update.yml`) SHALL leave the host with `/var/run/netns/bbc` bind-mounted from the network namespace of a long-running Gluetun container. The bind-mount SHALL be live (its inode matches the running Gluetun container's `/proc/<pid>/ns/net`) so `ip netns exec bbc …` and systemd's `NetworkNamespacePath=/var/run/netns/bbc` both target the same namespace.

#### Scenario: Fresh dev VM is provisioned end-to-end
- **WHEN** an operator runs `ansible-playbook deploy/ansible/bootstrap.yml --limit <host>` against a fresh VMware Fusion-hosted Debian arm64 guest (set up by `make setup-dev-host`) with valid NordVPN credentials supplied via inventory or extra vars
- **THEN** Podman is installed on the guest
- **AND** a Gluetun container is running, configured for NordVPN UK, with the in-container kill-switch enabled
- **AND** `/var/run/netns/bbc` exists and is a bind-mount of the Gluetun container's network namespace
- **AND** `ip netns list` on the guest includes `bbc`
- **AND** the script exits with status 0

#### Scenario: Bind-mount survives a Gluetun container restart
- **WHEN** the Gluetun container is restarted (e.g. `systemctl restart` of its unit, or a Podman-side restart)
- **THEN** once gluetun is up, its `ExecStartPost` starts `radiobox-bbc-netns.service` (without blocking), and `/var/run/netns/bbc` is re-bound to the new container's namespace by the time `radiobox-bbc-netns.service` reports active
- **AND** the bind-mount inode matches `/proc/$(podman inspect -f '{{.State.Pid}}' radiobox-gluetun)/ns/net`

#### Scenario: NordVPN credentials missing or invalid aborts early
- **WHEN** the bootstrap or update playbook runs without decryptable NordVPN credentials (`nordvpn_openvpn_user` / `nordvpn_openvpn_password`) for the target host in inventory or extra vars
- **THEN** the playbook exits non-zero before starting Gluetun or bind-mounting any netns
- **AND** the error names the missing or undecryptable secret input
- **AND** credentials that are present but rejected by NordVPN are not detected at deploy time; they surface at runtime as Gluetun AUTH_FAILED under the unit's restart backoff

### Requirement: Root namespace keeps its LAN default route and stops running an on-device VPN
The provisioning script SHALL leave root netns with its existing LAN default route, MUST stop and disable `nordlynxd` (and its associated systemd services) so root has no on-device VPN, and MUST NOT modify the LAN interface, sshd, or mDNS configuration.

#### Scenario: Root netns egress is direct LAN after provisioning
- **WHEN** the canonical deployment automation has run successfully on a host whose root netns previously egressed via NordVPN
- **THEN** `nordlynxd` is stopped and disabled in root netns
- **AND** `ip route show default` in root reports the original LAN-facing interface as the default
- **AND** SSH access to the VM and mDNS continue to work unchanged

### Requirement: `bbc` namespace has no LAN reachability
The `bbc` namespace SHALL have no route to the host's LAN; attempts to reach LAN addresses from inside `bbc` SHALL fail.

#### Scenario: LAN address is unreachable from `bbc`
- **WHEN** `ip netns exec bbc curl -sI --max-time 5 http://<host-lan-ip>` is run, where `<host-lan-ip>` is the address of the root netns default gateway (or any other address on the host's LAN)
- **THEN** the command fails (exit code non-zero; no HTTP response)

### Requirement: Gluetun container is healthy with kill-switch enabled
The verifier SHALL assert that the Gluetun container is reporting a healthy NordVPN connection and that its in-container firewall kill-switch is active.

#### Scenario: Gluetun reports Connected and kill-switch is on
- **WHEN** the verifier inspects the Gluetun container's status (via `podman inspect`, container health endpoint, or `podman logs` markers)
- **THEN** the container reports it has an active VPN connection to NordVPN
- **AND** the container's environment / configuration shows the kill-switch firewall is enabled
- **AND** the verifier passes the kill-switch probe

#### Scenario: Verifier flags a missing-or-disabled kill-switch as a failure
- **WHEN** Gluetun is running but its kill-switch is configured off
- **THEN** the verifier exits non-zero with a message identifying the kill-switch as the failed probe

### Requirement: CDP bridge from `bbc` into root via Gluetun port-map
The canonical deployment automation SHALL expose the Chromium container's CDP endpoint to the host's root netns at `127.0.0.1:9222` via a Gluetun port-map (`-p 127.0.0.1:9222:9222` on the Gluetun container's `podman run`). This bridge is the canonical mechanism for publishing a `bbc`-internal TCP port into root, and is the same mechanism the containerised resolver uses to publish its HTTP port. Containers joining Gluetun's netns via `--network=container:gluetun` cannot declare their own port maps; only the netns owner (Gluetun) can. Inside the Chromium container, Chromium MAY keep CDP bound on loopback (`127.0.0.1:9223`) and a co-located relay SHALL expose `0.0.0.0:9222` in the same netns. The deployment automation SHALL also keep Gluetun's firewall open for that listener via `FIREWALL_INPUT_PORTS=9222`.

#### Scenario: CDP is reachable from root after provisioning
- **WHEN** the canonical deployment automation has provisioned the guest with the Chromium container running
- **AND** an HTTP GET is made to `http://127.0.0.1:9222/json/version` from root netns on the guest
- **THEN** the response is HTTP 200 with a JSON body containing the running Chromium version

#### Scenario: CDP port is not exposed beyond the host's loopback
- **WHEN** an HTTP GET is made to `http://<guest-lan-ip>:9222/json/version` from another host on the LAN
- **THEN** the connection is refused or times out
- **AND** no CDP response is returned

#### Scenario: Bridge re-establishes after a Gluetun restart
- **WHEN** an operator runs `systemctl restart radiobox-gluetun` on the guest
- **THEN** within 30 seconds, `http://127.0.0.1:9222/json/version` is reachable from root again
- **AND** the JSON response reflects the freshly-launched Chromium container

### Requirement: Browser process survives Gluetun cycles without manual intervention
The Chromium container's systemd unit SHALL be lifecycle-bound to the Gluetun unit such that any Gluetun restart (WireGuard rekey, server cycle, operator-initiated `systemctl restart`) results in the Chromium container being recreated and reaching a CDP-reachable state without operator intervention. Repeated cycles SHALL NOT exhaust port bindings or accumulate orphan containers on the host.

#### Scenario: Single Gluetun cycle returns CDP to reachable
- **WHEN** an operator runs `systemctl restart radiobox-gluetun`
- **THEN** the Chromium container is restarted by the BindsTo cascade
- **AND** within 30 seconds `http://127.0.0.1:9222/json/version` returns HTTP 200 from root
- **AND** no operator-initiated cleanup of stale state is required

#### Scenario: Ten consecutive Gluetun cycles do not exhaust resources
- **WHEN** an operator cycles `radiobox-gluetun` ten times in succession with at least 5 seconds between cycles
- **THEN** after the tenth cycle, the Chromium container reaches a healthy CDP-reachable state
- **AND** `podman ps -a --filter name=radiobox-bbc-chromium` shows exactly one container (no leaked stopped containers)
- **AND** no leaked port bindings hold port 9222 inside `bbc`

### Requirement: Provisioning is idempotent
The update playbook SHALL be safe to re-run. Re-running on an already-provisioned host SHALL NOT mutate Gluetun's state, the netns bind-mount, or root nordlynxd state unless an input changed, and SHALL exit 0.

#### Scenario: Second run on an already-provisioned host is a no-op
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` a second time on a host where a previous convergence completed successfully
- **THEN** the script exits with status 0
- **AND** the Gluetun container is still running with the same identity (no recreate)
- **AND** `/var/run/netns/bbc` still exists with the same inode as before
- **AND** `nordlynxd` is still stopped and disabled
- **AND** the script logs indicate each mutating step was skipped ("already present" / "already running" / "already disabled")

#### Scenario: Partial prior state is detected and completed
- **WHEN** an operator runs the bootstrap or update playbook on a host where Podman is installed but the Gluetun container is not yet running
- **THEN** the script completes the remaining steps (starts Gluetun, bind-mounts the netns, disables `nordlynxd`)
- **AND** final state satisfies all other requirements in this capability

### Requirement: Validation probes are runnable standalone
The provisioning workflow SHALL expose a validation entry point, the verify playbook (`make verify-vm` / `make verify-pi`). It SHALL exercise the UK egress, no-LAN-from-`bbc`, namespace-presence and Gluetun-kill-switch invariants, and SHALL exit non-zero on any failure.

The namespace-presence and kill-switch invariants are state checks and run in the verification role. The kill-switch counts as on only when both `GLUETUN_FIREWALL=on` and `FIREWALL=on` are set. The UK egress and no-LAN round trips run in `deploy/satellite/verify.sh`.

#### Scenario: Verify script passes on a correctly provisioned host
- **WHEN** the verify playbook is run on a host that has been provisioned successfully
- **THEN** it reports each check (UK egress from `bbc`, LAN unreachable from `bbc`, `bbc` namespace present with its tunnel interface and bound to Gluetun, Gluetun healthy with kill-switch on) as passing
- **AND** it exits with status 0

#### Scenario: Verify script fails loudly when the `bbc` namespace is missing
- **WHEN** the verify playbook is run on a host where the `bbc` namespace does not exist or is not bound to a running Gluetun container
- **THEN** the namespace check fails before any behaviour probe runs
- **AND** it exits with a non-zero status

### Requirement: Gluetun and bbc-chromium services are Quadlet-managed `.container` units

The container lifecycle for Gluetun, the Chromium container, and the resolver container that all join Gluetun's `bbc` namespace SHALL be sourced from Quadlet `.container` files under `/etc/containers/systemd/`, which generate their corresponding `.service` units. Runtime service names SHALL be `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service`. The provisioner SHALL NOT install a `radiobox-vm-service` Quadlet source; removal of artefacts left by the pre-Quadlet provisioner is not part of the automation.

#### Scenario: Quadlet sources exist for all three services

- **WHEN** the canonical deployment automation completes
- **THEN** `/etc/containers/systemd/radiobox-gluetun.container` exists
- **AND** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists
- **AND** `/etc/containers/systemd/radiobox-resolver.container` exists
- **AND** `systemctl cat` for each `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service` shows they are generated from those Quadlet files

#### Scenario: Only Quadlet sources define the gluetun and bbc-chromium services

- **WHEN** the canonical deployment automation completes
- **THEN** it installs `radiobox-gluetun` and `radiobox-bbc-chromium` only as Quadlet sources under `/etc/containers/systemd/`, with no hand-authored `/etc/systemd/system/radiobox-gluetun.service` or `/etc/systemd/system/radiobox-bbc-chromium.service`
- **AND** it installs no `radiobox-vm-service` Quadlet
- **AND** removing artefacts left by the pre-Quadlet shell provisioner is not part of the automation (that one-time migration was retired on 2026-09-29)

#### Scenario: Behavioural semantics remain unchanged after migration

- **WHEN** the generated units are inspected and exercised
- **THEN** Gluetun still runs with `--cap-add=NET_ADMIN --device /dev/net/tun` and the same env-file/runtime settings used before migration
- **AND** Chromium and the resolver both join the `bbc` namespace via `Network=container:radiobox-gluetun`
- **AND** `BindsTo=`/`PartOf=`/`After=radiobox-gluetun.service` semantics relied upon by both Chromium and the resolver are preserved

### Requirement: Network isolation verification script validates Quadlet sources and generated services

The deployment verification SHALL include explicit checks that all three Quadlet source files (Gluetun, Chromium, resolver) exist with their canonical image refs and that their generated services are active, in addition to existing network-isolation assertions.

#### Scenario: verify script checks source and generated unit presence

- **WHEN** the verify playbook runs
- **THEN** it asserts that `/etc/containers/systemd/radiobox-gluetun.container`, `/etc/containers/systemd/radiobox-bbc-chromium.container`, and `/etc/containers/systemd/radiobox-resolver.container` exist with canonical `localhost/<unit>` image refs
- **AND** it asserts `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service` are active and resolve to Quadlet generator output
- **AND** failures are reported with actionable diagnostics pointing to the missing Quadlet source vs the failed generated service

#### Scenario: verify script still validates isolation guarantees

- **WHEN** verification runs after a successful setup
- **THEN** all existing isolation checks remain in place (e.g., public egress blocked in root but available in bbc via VPN)
- **AND** the playbook exits non-zero if either Quadlet-source checks or isolation checks fail

### Requirement: Gluetun port-map list includes the canonical 3000 entry

The Gluetun Quadlet source SHALL declare a port-publish for `127.0.0.1:3000:3000` alongside the existing `127.0.0.1:9222:9222`, so the resolver's HTTP listener (which now lives inside `bbc` via `Network=container:radiobox-gluetun`) is reachable from the orchestrator on root loopback. The corresponding Gluetun firewall input port (`FIREWALL_INPUT_PORTS`) SHALL include `3000` alongside `9222`.

#### Scenario: Both port-maps are declared in the Quadlet source

- **WHEN** an operator inspects `/etc/containers/systemd/radiobox-gluetun.container`
- **THEN** the file contains a `PublishPort=127.0.0.1:9222:9222` directive
- **AND** the file contains a `PublishPort=127.0.0.1:3000:3000` directive
- **AND** the file's `EnvironmentFile=` or inline env declares `FIREWALL_INPUT_PORTS` as `9222,3000` (or equivalent comma-separated list)

#### Scenario: Loopback 3000 binding hosts the resolver listener

- **WHEN** the Gluetun container is running and the resolver container has joined Gluetun's netns
- **AND** an operator runs `ss -lntp` in root netns
- **THEN** loopback port 3000 is held by the Podman/conmon process for Gluetun (the port-publish is bound by Gluetun, with the resolver's listener inside `bbc` as the upstream)
- **AND** the orchestrator's HTTP calls to `http://127.0.0.1:3000/...` reach the resolver successfully

#### Scenario: Resolver loses LAN-ip exposure when running in `bbc`

- **WHEN** another host on the LAN attempts `curl http://<guest-lan-ip>:3000/health`
- **THEN** the connection is refused or times out (the port-publish binds to `127.0.0.1` only)
- **AND** this is intentional — the resolver is reachable only from the guest's root loopback, which the orchestrator (running with `Network=host` in root) can call

### Requirement: Resolver container is a `bbc` netns resident alongside Gluetun and Chromium

The resolver SHALL run inside the `bbc` network namespace by joining Gluetun's netns (`Network=container:radiobox-gluetun`). The resolver SHALL be lifecycle-bound to Gluetun via `BindsTo=radiobox-gluetun.service` and `PartOf=radiobox-gluetun.service`, so a Gluetun cycle restarts the resolver alongside Chromium. The resolver SHALL have no direct LAN reachability — its only egress is via the Gluetun-terminated NordVPN UK tunnel.

#### Scenario: Resolver shares Gluetun's netns inode

- **WHEN** the resolver container is running
- **AND** an operator compares the network-namespace inode for `radiobox-resolver`, `radiobox-bbc-chromium`, `gluetun`, and `/var/run/netns/bbc`
- **THEN** all four values match

#### Scenario: Resolver egress is UK-routed

- **WHEN** the resolver makes an outbound HTTPS request (MediaSelector, BBC RSS feed, BBC Sounds)
- **THEN** the observed source IP geolocates to the UK
- **AND** the egress goes via Gluetun's WireGuard tunnel, not via any root-netns interface

#### Scenario: Resolver has no LAN reachability from inside bbc

- **WHEN** the resolver attempts a request to a host LAN address (e.g. an internal LAN service)
- **THEN** the request fails (no route from `bbc` to LAN)
- **AND** this is intentional — orchestrator/resolver communication crosses the boundary via Gluetun's `127.0.0.1:3000:3000` port-map, not via direct LAN

#### Scenario: Gluetun cycle restarts the resolver and Chromium together

- **WHEN** an operator runs `sudo systemctl restart radiobox-gluetun.service`
- **THEN** the BindsTo cascade restarts both `radiobox-bbc-chromium.service` and `radiobox-resolver.service`
- **AND** within 30 seconds, `curl -sf http://127.0.0.1:3000/health` returns 200 from root
- **AND** within 30 seconds, `curl -sf http://127.0.0.1:9222/json/version` returns 200 from root
- **AND** no operator-initiated cleanup of stale state is required

### Requirement: The deploy-time gluetun health gate recovers a wedge instead of hard-failing

The canonical deployment automation's gluetun readiness gate SHALL attempt recovery before failing the deploy. (The gate is the `Wait for Gluetun health endpoint` step that polls gluetun's control-server health after restarting the container.) On timeout, it SHALL perform a single container recreate
(`systemctl restart radiobox-gluetun`, whose `ExecStartPre` rebuilds the `bbc`
netns) and re-wait. A gluetun that remains degraded after the recovery attempt
SHALL surface as a warning rather than aborting an otherwise-successful deploy
(`failed=1`), because the rest of the stack deploys correctly without a warm
tunnel and only the BBC UK-egress tier is affected, which degrades gracefully.

#### Scenario: Transient gluetun wedge during deploy is recovered automatically

- **WHEN** the deploy restarts gluetun into a wedged state (e.g. a route-add conflict) and the readiness gate's first wait window times out
- **THEN** the deploy recreates the gluetun container once and re-waits for the control-server health endpoint
- **AND** if gluetun becomes healthy, the deploy continues to completion without operator intervention

#### Scenario: Persistently degraded gluetun does not abort an otherwise-good deploy

- **WHEN** gluetun is still degraded after the deploy's recovery attempt (e.g. an upstream VPN-server outage)
- **THEN** the deploy reports the degraded gluetun as a warning, not a failed task
- **AND** the remaining stack (env, quadlets, audio stack, non-BBC services) is left fully deployed and active

### Requirement: Egress inside `bbc` is judged UK-eligible by BBC
The `bbc` namespace SHALL egress through the tunnel that Gluetun terminates to NordVPN UK. The verifier SHALL judge UK eligibility the way BBC does, from `https://www.bbc.co.uk/userinfo` fetched inside `bbc`: the `X-Ip_is_uk_combined` field of its JSON body SHALL be `yes`, and the `X-Country` field is reported with the result. The root netns egress country is not probed.

#### Scenario: BBC judges the `bbc` egress UK-eligible
- **WHEN** `ip netns exec bbc curl -fsSL --max-time 10 https://www.bbc.co.uk/userinfo` is run
- **THEN** the JSON body carries `"X-Ip_is_uk_combined": "yes"`
- **AND** the verifier reports the `X-Country` value with the pass

#### Scenario: A VPN exit BBC has flagged fails the probe
- **WHEN** the `bbc` namespace egresses through an exit whose `X-Ip_is_uk_combined` field is not `yes`, or `bbc.co.uk/userinfo` is unreachable from `bbc`
- **THEN** the verifier fails the UK-egress probe, naming the field values it saw or the unreachable endpoint
- **AND** it exits with a non-zero status
