# orchestrator-packaging Specification

## Purpose
TBD - created by archiving change orchestrator-container-on-vm. Update Purpose after archive.

## Requirements

### Requirement: Orchestrator runs in a Podman container built from this repository

The Rust orchestrator binary SHALL run inside a Podman container produced by `crates/radiobox-orchestrator/Containerfile`. The image SHALL be a multi-stage build whose runtime layer contains only the statically-linked `radiobox` binary, `ca-certificates`, and any minimal runtime dependencies required for HTTPS calls. The image SHALL NOT contain Node, Chromium, or any toolchain artefacts. The image SHALL be tagged on the source-revision scheme `localhost/radiobox-orchestrator:debian-bookworm-<source-rev>` (see the image-build scenarios below).

#### Scenario: Image is built and loaded on the guest

- **WHEN** the canonical deployment automation runs the orchestrator image-delivery tasks
- **THEN** an image tagged `localhost/radiobox-orchestrator:debian-bookworm-<source-rev>` is built locally for `linux/arm64`, where `<source-rev>` is the short SHA of the last commit touching the orchestrator's build inputs (`crates/`, `Cargo.toml`, `Cargo.lock`), suffixed `-dirty-<epoch>` when those paths carry uncommitted changes
- **AND** the image is exported with `podman save -o` to an archive, copied to `/var/cache/radiobox/images/` on the guest, and loaded there with `podman load -i`
- **AND** `podman image exists localhost/radiobox-orchestrator:<tag>` returns 0 on the guest

#### Scenario: Image does not contain a Rust toolchain or Node/Chromium

- **WHEN** an operator inspects the image with `podman run --rm <tag> /bin/sh -c 'command -v cargo || echo absent'` and `command -v node || echo absent` and `command -v chromium || echo absent`
- **THEN** all three outputs are `absent`
- **AND** `podman image inspect` reports the image's compressed size is well under 80MB (target ~25MB; tolerated up to 80MB if `libssl3` is required)

#### Scenario: Image build is skipped when the orchestrator source revision is unchanged

- **WHEN** an operator re-runs `ansible-playbook deploy/ansible/update.yml --limit <host>` with no change to the orchestrator's build inputs (`crates/`, `Cargo.toml`, `Cargo.lock`) since the previous run, so the `debian-bookworm-<source-rev>` tag is unchanged
- **THEN** the second invocation does not invoke `podman build` or `podman save`, because the cached archive `.cache/radiobox/images/radiobox-orchestrator-<tag>.tar` already exists
- **AND** the archive copy to the guest reports unchanged and the image is not reloaded (idempotent push)
- **AND** the image delivery summary logs `orchestrator tag=<tag> action=reused`

### Requirement: Orchestrator is managed by a Quadlet `.container` unit

The orchestrator container SHALL be lifecycle-managed by a Quadlet `.container` unit installed at `/etc/containers/systemd/radiobox-orchestrator.container`. The Quadlet source SHALL generate a systemd unit named `radiobox-orchestrator.service`. The canonical deployment automation SHALL install the `.container` source, render `/etc/radiobox/orchestrator.env`, run `systemctl daemon-reload`, and `systemctl enable --now radiobox-orchestrator.service`.

#### Scenario: Quadlet source is present and unit is generated

- **WHEN** `ansible-playbook deploy/ansible/update.yml --limit <host>` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-orchestrator.container` exists with the canonical content from this repository
- **AND** `systemctl cat radiobox-orchestrator.service` reports the unit was generated from that Quadlet source (Quadlet's generator marker is visible in the unit header)
- **AND** `systemctl is-active radiobox-orchestrator.service` reports `active`

#### Scenario: Provisioning is idempotent for the orchestrator Quadlet

- **WHEN** an operator re-runs `ansible-playbook deploy/ansible/update.yml --limit <host>` on a guest where the Quadlet source is already canonical
- **THEN** the provisioner reports the source as already current (no rewrite)
- **AND** does not restart the unit
- **AND** the running container's identity (creation timestamp) is unchanged

### Requirement: Orchestrator container shares the host network namespace

The orchestrator container SHALL run with `Network=host` (Quadlet equivalent of `--network=host`) so that it lives in the VM's root netns. It SHALL bind its HTTP listener directly on the host's interface so the laptop CLI's existing LAN endpoint is unchanged across deploys. It SHALL NOT use a Podman bridge network or `PublishPort=` directives.

#### Scenario: Orchestrator HTTP port is reachable from the LAN

- **WHEN** the orchestrator container is running on the guest
- **AND** the laptop makes an HTTP GET to `/health` at the guest's LAN endpoint (`http://<guest-lan-ip>:8080/health`)
- **THEN** the request succeeds with the documented `/health` response shape
- **AND** no operator-side configuration change relative to slice 4 is required for the LAN reachability path

#### Scenario: Orchestrator reaches resolver via root loopback

- **WHEN** the orchestrator is running and resolver is running with `Network=host`
- **THEN** the orchestrator's HTTP calls to `http://127.0.0.1:3000/...` reach resolver successfully because both share the root netns loopback interface
- **AND** no `host.containers.internal` alias or bridge routing is configured

#### Scenario: Orchestrator reaches Ollama on the LAN

- **WHEN** the orchestrator is running and Ollama is reachable at `${OLLAMA_BASE_URL}` on the LAN (e.g. `http://mac-studio.local:11434`)
- **THEN** the orchestrator's HTTPS/HTTP calls to Ollama succeed because root netns has direct LAN egress
- **AND** no VPN routing affects those calls

### Requirement: Orchestrator container reads its environment from a host-mounted env file

The orchestrator container SHALL load its environment (`RADIOBOX_HTTP_LISTEN`, `RADIOBOX_PLAYBACK_TARGET`, `OLLAMA_BASE_URL`, `RESOLVER_URL`, `VM_SSH`, `SOCKS_PROXY`, and any other config it consumes today) from a host-mounted env file at `/etc/radiobox/orchestrator.env` referenced via `EnvironmentFile=`. The Quadlet unit SHALL NOT bake any config or secrets into the image.

#### Scenario: Env changes apply on restart without rebuilding the image

- **WHEN** an operator edits `/etc/radiobox/orchestrator.env` on the guest and runs `sudo systemctl restart radiobox-orchestrator.service`
- **THEN** the running orchestrator process sees the new environment values
- **AND** the image tag did not change

#### Scenario: Image does not contain orchestrator credentials

- **WHEN** an operator inspects the built orchestrator image's filesystem (e.g., `podman run --rm <tag> /bin/sh -c 'find / -name .env'`)
- **THEN** no env file with operator credentials is present
- **AND** the env file at `/etc/radiobox/orchestrator.env` is `0640` and owned by root with group access for the orchestrator runtime user

### Requirement: Orchestrator container is ordered after resolver but does not bind to it

The Quadlet unit SHALL declare `After=radiobox-resolver.service` and `Wants=radiobox-resolver.service`. It SHALL NOT declare `BindsTo=` or `PartOf=` against resolver. A resolver restart SHALL NOT cascade into an orchestrator restart.

#### Scenario: resolver restart does not restart the orchestrator

- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** `radiobox-orchestrator.service` remains active (its container's start time is unchanged)
- **AND** the orchestrator's HTTP listener stays bound on port 8080 throughout
- **AND** in-flight HTTP requests against the orchestrator either complete or surface an `resolver_unreachable` error per the MCP error contract

#### Scenario: Host boot starts both units in the right order

- **WHEN** the guest is booted from cold
- **THEN** `radiobox-resolver.service` starts before `radiobox-orchestrator.service`
- **AND** both end up active without manual intervention

### Requirement: Ansible update flow is the canonical orchestrator deployment path

The repository SHALL ship an Ansible update flow under `deploy/ansible/` that renders `/etc/radiobox/orchestrator.env`, transfers and loads the orchestrator image archive when needed, and restarts `radiobox-orchestrator.service` only when orchestrator-specific inputs changed.

#### Scenario: Upgrade path is image-build + image-load + restart

- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` against a provisioned guest
- **THEN** the flow (a) builds or reuses the dated orchestrator image, (b) loads it on the guest via an image archive, and (c) restarts `radiobox-orchestrator.service` only when orchestrator-specific inputs changed
- **AND** completes successfully against a verifier-passing guest
- **AND** the post-restart `/health` reports the new build's identifier (commit SHA or build timestamp surfaced via `/health`)

#### Scenario: Restart picks up the new image

- **WHEN** the orchestrator update flow completes
- **THEN** `podman inspect radiobox-orchestrator --format '{{.Image}}'` reports the new image's digest
- **AND** `GET /health` from the laptop reports the post-upgrade orchestrator process

### Requirement: Restarts leave no orphan processes or containers

The Quadlet-generated `radiobox-orchestrator.service` SHALL guarantee that a restart leaves no stale orchestrator processes from the prior instance holding port 8080. The Quadlet unit SHALL force-remove any prior container with the same name before starting.

#### Scenario: Restart after a clean stop

- **WHEN** an operator runs `sudo systemctl restart radiobox-orchestrator.service`
- **THEN** the prior container is stopped and removed
- **AND** the new container starts and binds port 8080 on its first attempt
- **AND** `podman ps -a --filter name=radiobox-orchestrator` shows exactly one container

#### Scenario: Restart with a pre-existing orphan listener on port 8080

- **WHEN** an operator runs `sudo systemctl restart radiobox-orchestrator.service`
- **AND** a stale process from a prior instance is holding port 8080
- **THEN** the unit's start-up either terminates the orphan or fails fast with a clear error
- **AND** the failure mode is observable in `journalctl -u radiobox-orchestrator.service`

### Requirement: Verifier covers orchestrator presence and reachability

The verify playbook (`make verify-*`) SHALL include probes that assert the following:
- (a) the Quadlet source is present and Quadlet-generated;
- (b) the unit is active and its loopback `/health` carries the documented body shape;
- (c) the orchestrator's `/health` endpoint is reachable from the laptop's LAN.

(a) and (b) are state checks and run in the verification role. (c) needs the control machine's vantage point and runs in `deploy/satellite/verify.sh`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `make verify-vm`
- **THEN** the probes report PASS for orchestrator Quadlet source presence
- **AND** PASS for the unit being Quadlet-sourced
- **AND** PASS for `curl -sf http://<guest-lan-ip>:8080/health` returning HTTP 200 with the documented body shape

#### Scenario: Verifier fails loudly when the orchestrator is missing

- **WHEN** the orchestrator Quadlet source is absent or the unit is inactive
- **THEN** the verifier reports the failing probe and points at `journalctl -u radiobox-orchestrator.service -n 50`
- **AND** exits non-zero
