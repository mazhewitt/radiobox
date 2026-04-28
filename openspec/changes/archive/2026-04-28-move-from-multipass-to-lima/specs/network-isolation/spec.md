## MODIFIED Requirements

### Requirement: Provisioning yields a `bbc` named netns backed by a Gluetun container
The provisioning script (`deploy/satellite/setup.sh`) SHALL leave the host with `/var/run/netns/bbc` bind-mounted from the network namespace of a long-running Gluetun container. The bind-mount SHALL be live (its inode matches the running Gluetun container's `/proc/<pid>/ns/net`) so `ip netns exec bbc …` and systemd's `NetworkNamespacePath=/var/run/netns/bbc` both target the same namespace. On the canonical macOS laptop development path, the host SHALL be a Lima-managed Linux guest whose provisioned state matches the Pi-target container/netns topology closely enough that the same setup and verify scripts run unchanged.

#### Scenario: Fresh dev VM is provisioned end-to-end
- **WHEN** `deploy/satellite/setup.sh` is run from the MacBook laptop against a fresh Lima-managed Debian arm64 guest with valid NordVPN credentials supplied via the expected env file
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
- **WHEN** `deploy/satellite/setup.sh` is run without valid NordVPN credentials in the expected env file
- **THEN** the script exits non-zero before bind-mounting any netns or stopping `nordlynxd` in root
- **AND** the error message names the expected env keys and points at `deploy/satellite/README.md`