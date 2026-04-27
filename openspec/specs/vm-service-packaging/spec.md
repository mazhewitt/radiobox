# vm-service-packaging

## Purpose
Describe the container packaging and deployment lifecycle for the Fastify vm-service running on the VM, including image build, Quadlet management, runtime configuration, and upgrade behavior.

## Requirements

### Requirement: Fastify control side runs in a Podman container built from this repository

The Fastify HTTP control side of vm-service SHALL run inside a Podman container produced by `vm-service/Containerfile`. The image SHALL bundle the built `dist/` plus production `node_modules` and the `bbc-netns-radiobox-vm.conf` (or equivalent runtime config it needs). The image SHALL NOT include Chromium, Xvfb, or any browser binaries - those live in the separate `radiobox-bbc-chromium` image.

#### Scenario: Image is built and loaded on the guest

- **WHEN** the deploy/build pipeline runs `deploy/satellite/build-and-push-vm-service.sh`
- **THEN** an image tagged `localhost/radiobox-vm-service:debian-trixie-<YYYYMMDD>` is built locally
- **AND** the image is loaded onto the guest via `podman save | ssh ... podman load`
- **AND** `podman image exists localhost/radiobox-vm-service:<tag>` returns 0 on the guest

#### Scenario: Image does not contain a Chromium binary

- **WHEN** an operator inspects the image with `podman run --rm localhost/radiobox-vm-service:<tag> /bin/sh -c 'command -v chromium || echo absent'`
- **THEN** the output is `absent`
- **AND** `podman image inspect` reports the image's compressed size is well under the Chromium image's size (Fastify image targets ~120MB; Chromium image is ~600MB+)

#### Scenario: Image build is skipped if the dated tag already exists locally

- **WHEN** an operator runs `deploy/satellite/build-and-push-vm-service.sh` twice on the same calendar day with no changes to `vm-service/`
- **THEN** the second invocation logs that the local image with the dated tag already exists
- **AND** does not invoke `podman build`
- **AND** still ensures the guest has the image (idempotent push)

### Requirement: Fastify is managed by a Quadlet `.container` unit

The Fastify container SHALL be lifecycle-managed by a Quadlet `.container` unit installed at `/etc/containers/systemd/radiobox-vm-service.container`. The Quadlet source SHALL generate a systemd unit named `radiobox-vm-service.service`. The provisioner (`deploy/satellite/provision-guest.sh`) SHALL copy the `.container` source into place, run `systemctl daemon-reload`, and `systemctl enable --now radiobox-vm-service.service`.

#### Scenario: Quadlet source is present and unit is generated

- **WHEN** `deploy/satellite/setup.sh` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-vm-service.container` exists with the canonical content from this repository
- **AND** `systemctl cat radiobox-vm-service.service` reports the unit was generated from that Quadlet source (Quadlet's generator marker is visible in the `# /run/systemd/generator/radiobox-vm-service.service` header)
- **AND** `systemctl is-active radiobox-vm-service.service` reports `active`

#### Scenario: Provisioning is idempotent for the Fastify Quadlet

- **WHEN** `deploy/satellite/setup.sh` is re-run on a guest where the Quadlet source is already canonical
- **THEN** the provisioner reports the source as already current (no rewrite)
- **AND** does not restart the unit
- **AND** the running container's identity (creation timestamp) is unchanged

#### Scenario: Hand-written legacy unit file is removed

- **WHEN** `deploy/satellite/setup.sh` has run on a guest where the legacy `/etc/systemd/system/vm-service.service` previously existed
- **THEN** the legacy file no longer exists at that path
- **AND** `systemctl cat vm-service.service` returns "no such unit" (or equivalent)
- **AND** the canonical unit source for Fastify is exclusively the Quadlet `.container` file

### Requirement: Fastify container shares the host network namespace

The Fastify container SHALL run with `Network=host` (Quadlet equivalent of `--network=host`). It SHALL bind its HTTP listener directly on the host's interface so the laptop orchestrator's existing LAN endpoint is unchanged. It SHALL NOT use a Podman bridge network or `PublishPort=` directives.

#### Scenario: Fastify port is reachable from the LAN at the existing endpoint

- **WHEN** the Fastify container is running on the guest
- **AND** the laptop makes an HTTP GET to `/health` at the guest's existing LAN endpoint (`http://<guest-lan-ip>:3000/health`)
- **THEN** the request succeeds with the slice-3 response shape
- **AND** no operator-side configuration change relative to slice 3 is required

#### Scenario: Fastify reaches Chromium CDP via root loopback unchanged

- **WHEN** Fastify is running and Chromium is running with the slice-3 Gluetun port-map (`127.0.0.1:9222:9222`)
- **THEN** Fastify's CDP connection to `http://127.0.0.1:9222` succeeds because Fastify shares the host netns and the loopback interface is the same one Gluetun publishes to
- **AND** no `host.containers.internal` alias or bridge routing is configured

### Requirement: Fastify container mounts the BBC storage state from the host

The Fastify container SHALL mount the BBC ID storage state file (`bbc-storage-state.json`) from a host path so that authenticated session state survives container restarts and image upgrades. The mount path inside the container SHALL match the path Fastify reads via the `STORAGE_STATE_PATH` env var.

#### Scenario: Storage state survives a container restart

- **WHEN** an authenticated BBC session is captured and saved to `bbc-storage-state.json`
- **AND** an operator runs `sudo systemctl restart radiobox-vm-service`
- **THEN** the next `/status` call reports `session.authenticated: true`
- **AND** no fresh login was performed

#### Scenario: Storage state survives an image upgrade

- **WHEN** an operator runs `deploy/vm/deploy.sh` with a new image tag
- **AND** the prior session was authenticated
- **THEN** after the upgrade, `/status` reports `session.authenticated: true`
- **AND** the storage state file's mtime on the host is from before the upgrade

### Requirement: Fastify container reads its environment from a host-mounted env file

The Fastify container SHALL load its environment (`BBC_ID_EMAIL`, `BBC_ID_PASSWORD`, `STORAGE_STATE_PATH`, `CDP_URL`, `PORT`, `HOST`) from a host-mounted env file rather than baking secrets into the image. The Quadlet unit SHALL reference the env file via `EnvironmentFile=` (Quadlet pass-through) so secrets remain on the host filesystem.

#### Scenario: Env changes apply on restart without rebuilding the image

- **WHEN** an operator edits `vm-service/.env` on the laptop and re-runs `deploy/vm/deploy.sh`
- **THEN** the deploy script syncs the new env file to the host path the Quadlet unit references
- **AND** restarts `radiobox-vm-service.service`
- **AND** the running Fastify process sees the new environment values
- **AND** the image tag did not change

#### Scenario: Image does not contain BBC credentials

- **WHEN** an operator inspects the built Fastify image's filesystem (e.g., `podman run --rm <tag> cat /etc/environment` or grep through the layered FS)
- **THEN** no BBC ID credentials, NordVPN keys, or other secrets are present in any image layer

### Requirement: deploy/vm/deploy.sh upgrades the Fastify container in place

The vm-service deploy script SHALL ship a new image tag and restart the Quadlet-managed unit. It SHALL NOT rsync `dist/`, run `npm install` on the guest, or write any systemd unit file. Pre-existing legacy paths (the `dist/` rsync, on-guest `npm install`, `refresh_vm_service_unit`, the standalone `prepare_browser_runtime` step) SHALL be removed.

#### Scenario: Upgrade path is image-build + image-load + restart

- **WHEN** an operator runs `deploy/vm/deploy.sh` against a provisioned guest
- **THEN** the script (a) builds a new vm-service image, (b) loads it on the guest via `podman save | podman load`, (c) syncs the env file, (d) restarts `radiobox-vm-service.service`
- **AND** does not invoke `rsync` for `dist/`, `npm install` on the guest, or any systemd unit-file writing step
- **AND** completes successfully against a verifier-passing guest

#### Scenario: Restart picks up the new image

- **WHEN** `deploy/vm/deploy.sh` completes
- **THEN** `podman inspect radiobox-vm-service --format '{{.Image}}'` reports the new image's digest
- **AND** `/status` from the laptop reports the post-upgrade Fastify process

### Requirement: Restarts leave no orphan processes or containers

The Quadlet-generated `radiobox-vm-service.service` SHALL guarantee that a restart leaves no stale Fastify processes from the prior instance holding port 3000. The Quadlet unit's `ExecStartPre=` (or equivalent Quadlet directive) SHALL force-remove any prior container with the same name before starting.

#### Scenario: Restart after a clean stop

- **WHEN** an operator runs `sudo systemctl restart radiobox-vm-service`
- **THEN** the prior container is stopped and removed
- **AND** the new container starts and binds port 3000 on its first attempt
- **AND** `podman ps -a --filter name=radiobox-vm-service` shows exactly one container (no leaked stopped containers)

#### Scenario: Restart with a pre-existing orphan listener on port 3000

- **WHEN** an operator runs `sudo systemctl restart radiobox-vm-service`
- **AND** a stale process (e.g., a leftover bare `node index.js` from a prior unit) is holding port 3000
- **THEN** the unit's start-up either terminates the orphan or fails fast with a clear error
- **AND** the failure mode is observable in `journalctl -u radiobox-vm-service.service`
