## MODIFIED Requirements

### Requirement: Provisioning yields a `bbc` named netns backed by a Gluetun container
The canonical deployment automation flow (`deploy/ansible/bootstrap.yml` or `deploy/ansible/update.yml`) SHALL leave the host with `/var/run/netns/bbc` bind-mounted from the network namespace of a long-running Gluetun container. The bind-mount SHALL be live (its inode matches the running Gluetun container's `/proc/<pid>/ns/net`) so `ip netns exec bbc …` and systemd's `NetworkNamespacePath=/var/run/netns/bbc` both target the same namespace.

#### Scenario: Fresh dev VM is provisioned end-to-end
- **WHEN** an operator runs `ansible-playbook deploy/ansible/bootstrap.yml --limit laptop_vms` against a fresh SSH-reachable Lima-managed Debian arm64 guest with decryptable VPN credentials in the inventory secrets
- **THEN** Podman is installed on the guest
- **AND** a Gluetun container is running, configured for NordVPN UK, with the in-container kill-switch enabled
- **AND** `/var/run/netns/bbc` exists and is a bind-mount of the Gluetun container's network namespace
- **AND** `ip netns list` on the guest includes `bbc`
- **AND** the playbook exits with status 0

#### Scenario: Bind-mount survives a Gluetun container restart
- **WHEN** the Gluetun container is restarted by systemd or Podman on a provisioned host
- **THEN** `/var/run/netns/bbc` is re-bound to the new container's namespace by the time the unit reports active
- **AND** the bind-mount inode matches the Gluetun container's live network namespace inode

#### Scenario: Missing or undecryptable VPN credentials abort early
- **WHEN** the bootstrap or update playbook runs without decryptable VPN credentials for the target host
- **THEN** the playbook exits non-zero before bind-mounting any netns or stopping `nordlynxd` in root
- **AND** the error names the missing secret inputs

### Requirement: Provisioning is idempotent
The canonical deployment automation flow SHALL be safe to re-run. Re-running on an already-provisioned host SHALL NOT mutate Gluetun's state, the netns bind-mount, or root `nordlynxd` state unless one of the deployment inputs changed, and SHALL exit 0.

#### Scenario: Second run on an already-provisioned host is a no-op
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` a second time on a host where a previous run completed successfully and no relevant vars, secrets, or images changed
- **THEN** the playbook exits with status 0
- **AND** the Gluetun container keeps the same running identity
- **AND** `/var/run/netns/bbc` still exists with the same inode as before
- **AND** `nordlynxd` remains stopped and disabled

#### Scenario: Partial prior state is detected and completed
- **WHEN** the update playbook runs on a host where Podman is installed but the Gluetun container is not yet running
- **THEN** the playbook completes the remaining steps needed to start Gluetun, bind-mount the namespace, and disable `nordlynxd`
- **AND** final state satisfies the other network-isolation requirements