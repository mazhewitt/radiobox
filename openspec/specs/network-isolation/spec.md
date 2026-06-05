# network-isolation

## Purpose
Describe the network-isolation capability for provisioning a `bbc` network namespace backed by Gluetun, preserving direct LAN access in the root namespace while routing BBC-sensitive traffic through a UK VPN path.
## Requirements
### Requirement: Provisioning yields a `bbc` named netns backed by a Gluetun container
The canonical deployment automation (`ansible-playbook deploy/ansible/bootstrap.yml` and `update.yml`) SHALL leave the host with `/var/run/netns/bbc` bind-mounted from the network namespace of a long-running Gluetun container. The bind-mount SHALL be live (its inode matches the running Gluetun container's `/proc/<pid>/ns/net`) so `ip netns exec bbc …` and systemd's `NetworkNamespacePath=/var/run/netns/bbc` both target the same namespace.

#### Scenario: Fresh dev VM is provisioned end-to-end
- **WHEN** an operator runs `ansible-playbook deploy/ansible/bootstrap.yml --limit <host>` from the MacBook laptop against a fresh Lima-managed Debian arm64 guest with valid NordVPN credentials supplied via inventory or extra vars
- **THEN** Podman is installed on the guest
- **AND** a Gluetun container is running, configured for NordVPN UK, with the in-container kill-switch enabled
- **AND** `/var/run/netns/bbc` exists and is a bind-mount of the Gluetun container's network namespace
- **AND** `ip netns list` on the guest includes `bbc`
- **AND** the script exits with status 0

#### Scenario: Bind-mount survives a Gluetun container restart
- **WHEN** the Gluetun container is restarted (e.g. `systemctl restart` of its unit, or a Podman-side restart)
- **THEN** `/var/run/netns/bbc` is re-bound to the new container's namespace by the time the unit reports active
- **AND** the bind-mount inode matches `/proc/$(podman inspect -f '{{.State.Pid}}' gluetun)/ns/net`

#### Scenario: NordVPN credentials missing or invalid aborts early
- **WHEN** the canonical deployment automation is run without valid NordVPN credentials in inventory or extra vars
- **THEN** the script exits non-zero before bind-mounting any netns or stopping `nordlynxd` in root
- **AND** the error message names the expected env keys and points at `deploy/satellite/README.md`

### Requirement: Root namespace keeps its LAN default route and stops running an on-device VPN
The provisioning script SHALL leave root netns with its existing LAN default route, MUST stop and disable `nordlynxd` (and its associated systemd services) so root has no on-device VPN, and MUST NOT modify the LAN interface, sshd, or mDNS configuration.

#### Scenario: Root netns egress is direct LAN after provisioning
- **WHEN** the canonical deployment automation has run successfully on a host whose root netns previously egressed via NordVPN
- **THEN** `nordlynxd` is stopped and disabled in root netns
- **AND** `ip route show default` in root reports the original LAN-facing interface as the default
- **AND** SSH access to the VM and mDNS continue to work unchanged

### Requirement: Egress inside `bbc` is UK-routed via the Gluetun-terminated tunnel
The `bbc` namespace SHALL egress through the WireGuard tunnel that Gluetun terminates to NordVPN UK for IP-geolocated requests. The verification probe MAY use `ifconfig.co/country-iso` as its primary endpoint and `ipinfo.io/country` as a documented fallback.

#### Scenario: Geolocated probe from `bbc` returns a UK IP
- **WHEN** `ip netns exec bbc curl -s --max-time 10 https://ifconfig.co/country-iso` is run
- **THEN** the response body is `GB`

#### Scenario: Fallback endpoint is used if the primary is unreachable
- **WHEN** the primary endpoint `ifconfig.co/country-iso` returns a non-2xx status or is unreachable
- **THEN** the verifier retries against `ipinfo.io/country`
- **AND** the response body from the fallback is `GB`

#### Scenario: Geolocated probe from root netns returns the home/LAN-exit country
- **WHEN** `curl -s --max-time 10 https://ifconfig.co/country-iso` is run in the root netns
- **THEN** the command succeeds and the response body is the operator's LAN-exit country (not necessarily `GB`)
- **AND** the verifier reports this value informationally without failing on it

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
The provisioning workflow SHALL expose a validation entry point (`deploy/satellite/verify.sh`) that exercises UK egress, root-netns-egress informational, no-LAN-from-`bbc`, namespace-presence, and Gluetun-kill-switch invariants and exits non-zero on any failure.

#### Scenario: Verify script passes on a correctly provisioned host
- **WHEN** `deploy/satellite/verify.sh` is run on a host that has been provisioned successfully
- **THEN** it reports each probe (UK egress from `bbc`, root informational, LAN unreachable from `bbc`, `bbc` namespace present and bound to Gluetun, Gluetun connected with kill-switch on) as passing
- **AND** it exits with status 0

#### Scenario: Verify script fails loudly when the `bbc` namespace is missing
- **WHEN** `deploy/satellite/verify.sh` is run on a host where the `bbc` namespace does not exist or is not bound to a running Gluetun container
- **THEN** it reports the missing namespace as the first failure
- **AND** it exits with a non-zero status

### Requirement: Gluetun and bbc-chromium services are Quadlet-managed `.container` units

The container lifecycle for Gluetun, the Chromium container, and the resolver container that all join Gluetun's `bbc` namespace SHALL be sourced from Quadlet `.container` files under `/etc/containers/systemd/`, which generate their corresponding `.service` units. Runtime service names SHALL be `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service`. The legacy `radiobox-vm-service.service` and its Quadlet source SHALL be removed by the provisioner.

#### Scenario: Quadlet sources exist for all three services

- **WHEN** the canonical deployment automation completes
- **THEN** `/etc/containers/systemd/radiobox-gluetun.container` exists
- **AND** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists
- **AND** `/etc/containers/systemd/radiobox-resolver.container` exists
- **AND** `systemctl cat` for each `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service` shows they are generated from those Quadlet files

#### Scenario: Legacy hand-authored units and the legacy vm-service Quadlet are removed

- **WHEN** setup runs on a host that still has `/etc/systemd/system/radiobox-gluetun.service`, `/etc/systemd/system/radiobox-bbc-chromium.service`, or `/etc/containers/systemd/radiobox-vm-service.container`
- **THEN** all three legacy paths are removed
- **AND** only Quadlet-generated units remain authoritative
- **AND** `systemctl cat radiobox-vm-service.service` returns "no such unit"

#### Scenario: Behavioural semantics remain unchanged after migration

- **WHEN** the generated units are inspected and exercised
- **THEN** Gluetun still runs with `--cap-add=NET_ADMIN --device /dev/net/tun` and the same env-file/runtime settings used before migration
- **AND** Chromium and the resolver both join the `bbc` namespace via `Network=container:radiobox-gluetun`
- **AND** `BindsTo=`/`PartOf=`/`After=radiobox-gluetun.service` semantics relied upon by both Chromium and the resolver are preserved

### Requirement: Network isolation verification script validates Quadlet sources and generated services

The deployment verification SHALL include explicit checks that all three Quadlet source files (Gluetun, Chromium, resolver) exist and that their generated services are active, in addition to existing network-isolation assertions. The verifier SHALL assert the legacy `radiobox-vm-service.{container,service}` paths are absent.

#### Scenario: verify script checks source and generated unit presence

- **WHEN** `deploy/satellite/verify.sh` runs
- **THEN** it asserts that `/etc/containers/systemd/radiobox-gluetun.container`, `/etc/containers/systemd/radiobox-bbc-chromium.container`, and `/etc/containers/systemd/radiobox-resolver.container` all exist
- **AND** it asserts `systemctl is-enabled` and `systemctl is-active` are healthy for `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service`
- **AND** it asserts `/etc/containers/systemd/radiobox-vm-service.container` does NOT exist
- **AND** failures are reported with actionable diagnostics pointing to the missing Quadlet source vs the failed generated service

#### Scenario: verify script still validates isolation guarantees

- **WHEN** verification runs after a successful setup
- **THEN** all existing isolation checks remain in place (e.g., public egress blocked in root but available in bbc via VPN)
- **AND** the script exits non-zero if either Quadlet-source checks or isolation checks fail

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

