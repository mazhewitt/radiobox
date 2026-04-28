## MODIFIED Requirements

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

### Requirement: Gluetun and bbc-chromium services are Quadlet-managed `.container` units

The container lifecycle for Gluetun, the Chromium container, and the resolver container that all join Gluetun's `bbc` namespace SHALL be sourced from Quadlet `.container` files under `/etc/containers/systemd/`, which generate their corresponding `.service` units. Runtime service names SHALL be `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service`. The legacy `radiobox-vm-service.service` and its Quadlet source SHALL be removed by the provisioner.

#### Scenario: Quadlet sources exist for all three services

- **WHEN** `deploy/satellite/setup.sh` completes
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

## ADDED Requirements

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
