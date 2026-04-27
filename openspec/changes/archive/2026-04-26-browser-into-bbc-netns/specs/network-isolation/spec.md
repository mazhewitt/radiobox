## ADDED Requirements

### Requirement: CDP bridge from `bbc` into root via Gluetun port-map
The provisioning script SHALL expose the Chromium container's CDP endpoint to the host's root netns at `127.0.0.1:9222` via a Gluetun port-map (`-p 127.0.0.1:9222:9222` on the Gluetun container's `podman run`). This bridge is the canonical mechanism for publishing a `bbc`-internal TCP port into root, and is the same mechanism slice 4's containerised vm-service will use to publish its HTTP port. Containers joining Gluetun's netns via `--network=container:gluetun` cannot declare their own port maps; only the netns owner (Gluetun) can. Inside the Chromium container, Chromium MAY keep CDP bound on loopback (`127.0.0.1:9223`) and a co-located relay SHALL expose `0.0.0.0:9222` in the same netns. The provisioning script SHALL also keep Gluetun's firewall open for that listener via `FIREWALL_INPUT_PORTS=9222`.

#### Scenario: CDP is reachable from root after provisioning
- **WHEN** `deploy/satellite/setup.sh` has provisioned the guest with the Chromium container running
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
