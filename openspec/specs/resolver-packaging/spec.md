# resolver-packaging Specification

## Purpose
TBD - created by archiving change resolver-consolidation. Update Purpose after archive.

## Requirements

### Requirement: Resolver runs in a Podman container built from this repository

The unified resolver service SHALL run inside a Podman container produced by `resolver/Containerfile`. The image SHALL bundle the built `dist/` plus production `node_modules` and any runtime config the resolver reads. The image SHALL NOT include Chromium (which lives in the separate `radiobox-bbc-chromium` image) and SHALL NOT include the Rust orchestrator binary. The image SHALL be tagged on the dated scheme `localhost/radiobox-resolver:debian-trixie-<YYYYMMDD>` to match the slice-3/4/5 image conventions.

#### Scenario: Image is built and loaded on the guest

- **WHEN** the canonical deployment automation runs the resolver image-delivery tasks
- **THEN** an image tagged `localhost/radiobox-resolver:debian-trixie-<YYYYMMDD>` is built locally for `linux/arm64`
- **AND** the image is loaded onto the guest via `podman save | ssh ... podman load`
- **AND** `podman image exists localhost/radiobox-resolver:<tag>` returns 0 on the guest

#### Scenario: Image does not contain a Chromium binary or the orchestrator

- **WHEN** an operator inspects the image with `podman run --rm <tag> /bin/sh -c 'command -v chromium || echo absent; command -v radiobox || echo absent'`
- **THEN** both outputs are `absent`
- **AND** `podman image inspect` reports the image's compressed size is comparable to the slice-4 vm-service image (target ~120MB)

#### Scenario: Image build is skipped if the dated tag already exists locally

- **WHEN** an operator re-runs `ansible-playbook deploy/ansible/update.yml --limit <host>` with no resolver source changes on the same day
- **THEN** the second invocation logs that the local image with the dated tag already exists
- **AND** does not invoke `podman build`
- **AND** still ensures the guest has the image (idempotent push)

### Requirement: Resolver is managed by a Quadlet `.container` unit

The resolver container SHALL be lifecycle-managed by a Quadlet `.container` unit installed at `/etc/containers/systemd/radiobox-resolver.container`. The Quadlet source SHALL generate a systemd unit named `radiobox-resolver.service`. The canonical deployment automation SHALL install the `.container` source, render `/etc/radiobox/resolver.env`, run `systemctl daemon-reload`, and `systemctl enable --now radiobox-resolver.service`.

#### Scenario: Quadlet source is present and unit is generated

- **WHEN** `ansible-playbook deploy/ansible/update.yml --limit <host>` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-resolver.container` exists with the canonical content from this repository
- **AND** `systemctl cat radiobox-resolver.service` reports the unit was generated from that Quadlet source (Quadlet's generator marker is visible in the unit header)
- **AND** `systemctl is-active radiobox-resolver.service` reports `active`

#### Scenario: Provisioning is idempotent for the resolver Quadlet

- **WHEN** an operator re-runs `ansible-playbook deploy/ansible/update.yml --limit <host>` on a guest where the Quadlet source is already canonical
- **THEN** the provisioner reports the source as already current (no rewrite)
- **AND** does not restart the unit
- **AND** the running container's identity (creation timestamp) is unchanged

#### Scenario: Legacy vm-service Quadlet and image are removed

- **WHEN** the canonical deployment automation has run on a guest where the legacy `radiobox-vm-service.container` Quadlet source previously existed
- **THEN** `/etc/containers/systemd/radiobox-vm-service.container` no longer exists
- **AND** `systemctl cat radiobox-vm-service.service` returns "no such unit" (or equivalent)
- **AND** `podman image exists localhost/radiobox-vm-service:<any-tag>` returns non-zero on the guest after the legacy image cleanup step
- **AND** the running container set on the guest contains exactly one resolver container (no parallel vm-service container)

### Requirement: Resolver container joins the `bbc` network namespace via Gluetun

The resolver container SHALL run with `Network=container:radiobox-gluetun` (Quadlet equivalent of `--network=container:gluetun`). It SHALL bind its HTTP listener inside the `bbc` netns on `0.0.0.0:3000` and rely on the existing Gluetun port-map (`PublishPort=127.0.0.1:3000:3000` declared on the Gluetun Quadlet) to expose the listener back into root for the orchestrator to call. The resolver SHALL NOT use a Podman bridge network, SHALL NOT declare `PublishPort=` on its own Quadlet (only the netns owner can), and SHALL NOT bind anything in root netns.

#### Scenario: Resolver shares the `bbc` namespace inode

- **WHEN** the resolver container is running on the guest
- **AND** an operator compares the network-namespace inode for `radiobox-resolver`, `radiobox-bbc-chromium`, `gluetun`, and `/var/run/netns/bbc`
- **THEN** all four inode values match

#### Scenario: Resolver port is reachable on root loopback at 127.0.0.1:3000

- **WHEN** the resolver container is running and Gluetun's port-map is in effect
- **AND** the orchestrator (running in root netns with `Network=host`) makes an HTTP GET to `http://127.0.0.1:3000/health`
- **THEN** the request succeeds with a 200 response
- **AND** no operator-side configuration change relative to slice 5 is required for the orchestrator-to-resolver call

#### Scenario: Resolver has no LAN reachability beyond Gluetun's port-map

- **WHEN** another host on the LAN attempts to reach `http://<guest-lan-ip>:3000/resolve`
- **THEN** the connection is refused or times out (the port-map binds only on `127.0.0.1`)
- **AND** the resolver itself, when probed for direct egress, only sees the Gluetun-owned default route (no LAN gateway)

### Requirement: Resolver container reads its environment from a host-mounted env file

The resolver container SHALL load its environment (`BBC_ID_EMAIL`, `BBC_ID_PASSWORD`, `STORAGE_STATE_PATH`, `CDP_URL`, `PORT`, `HOST`, plus any new resolver-specific env such as `RSS_BASE_URL` if introduced) from a host-mounted env file at `/etc/radiobox/resolver.env` referenced via `EnvironmentFile=`. Secrets SHALL NOT be baked into the image.

#### Scenario: Env changes apply on restart without rebuilding the image

- **WHEN** an operator edits `/etc/radiobox/resolver.env` on the guest and runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** the running resolver process sees the new environment values
- **AND** the image tag did not change

#### Scenario: Image does not contain BBC credentials

- **WHEN** an operator inspects the built resolver image's filesystem
- **THEN** no BBC ID credentials, NordVPN keys, or other secrets are present in any image layer
- **AND** the env file at `/etc/radiobox/resolver.env` is `0640` and owned by root

### Requirement: Resolver container mounts the BBC storage state from the host

The resolver container SHALL mount the BBC ID storage state file (`bbc-storage-state.json`) from a host path so authenticated session state survives container restarts and image upgrades. The mount path inside the container SHALL match the path the resolver reads via the `STORAGE_STATE_PATH` env var (default `/app/bbc-storage-state.json`).

#### Scenario: Storage state survives a container restart

- **WHEN** an authenticated BBC session is captured and saved to `bbc-storage-state.json`
- **AND** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** the next `/status` call reports `session.authenticated: true`
- **AND** no fresh login was performed

#### Scenario: Storage state survives an image upgrade

- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` with a new resolver image input
- **AND** the prior session was authenticated
- **THEN** after the upgrade, `/status` reports `session.authenticated: true`
- **AND** the storage state file's mtime on the host is from before the upgrade

### Requirement: Resolver container mounts the catalog snapshot from the host

The resolver container SHALL mount the podcast catalog snapshot file (`catalog-snapshot.json`) from a host path so the last good directory fetch survives container restarts (the unit's `ExecStartPre podman rm -f` destroys the writable layer on every start). The mount path inside the container SHALL match the path the resolver reads via the `RADIOBOX_CATALOG_SNAPSHOT_PATH` env var (default `/app/catalog-snapshot.json`). Provisioning SHALL seed the host file as an empty file before the unit starts (so podman bind-mounts a file, not a directory); the seed SHALL be empty — not valid JSON — so a never-written snapshot is reported as `source: empty`, not as a 0-entry snapshot.

#### Scenario: Catalog snapshot survives a restart with the directory unreachable

- **WHEN** a prior resolver start fetched the podcast directory successfully (writing the snapshot through the mount)
- **AND** the resolver is restarted while `bbc.co.uk` is unreachable
- **THEN** startup logs `catalog loaded: <N> entries (source: snapshot)` with the full prior entry count
- **AND** search requests are served (no 404 on catalog grounds)

#### Scenario: Virgin host reports an honest empty catalog

- **WHEN** a freshly provisioned host starts the resolver with the directory unreachable and only the seeded-empty snapshot present
- **THEN** startup logs `catalog loaded: 0 entries (source: empty)` — not `source: snapshot`

### Requirement: Resolver container is ordered after Gluetun and binds to its lifecycle

The Quadlet unit SHALL declare `After=radiobox-gluetun.service`, `Wants=radiobox-gluetun.service`, `BindsTo=radiobox-gluetun.service`, and `PartOf=radiobox-gluetun.service` so that the resolver follows Gluetun cycles the way the existing slice-3 Chromium container does (Chromium, the resolver, and Gluetun all share the `bbc` netns and must restart together). It SHALL NOT declare any dependency on the orchestrator unit.

#### Scenario: Gluetun cycle restarts the resolver

- **WHEN** an operator runs `sudo systemctl restart radiobox-gluetun.service`
- **THEN** the BindsTo cascade also restarts the resolver container
- **AND** within 30 seconds `curl -sf http://127.0.0.1:3000/health` returns 200 from root
- **AND** no operator-initiated cleanup of stale state is required

#### Scenario: Ten consecutive Gluetun cycles do not exhaust resources

- **WHEN** an operator cycles `radiobox-gluetun.service` ten times in succession with at least 5 seconds between cycles
- **THEN** after the tenth cycle, the resolver container reaches a healthy state with `/health` reachable from root
- **AND** `podman ps -a --filter name=radiobox-resolver` shows exactly one container (no leaked stopped containers)

### Requirement: Ansible update flow is the canonical resolver deployment path

The repository SHALL ship an Ansible update flow under `deploy/ansible/` that renders `/etc/radiobox/resolver.env`, transfers and loads the resolver image archive when needed, and restarts `radiobox-resolver.service` only when resolver-specific inputs changed.

#### Scenario: Upgrade path is image-build + image-load + restart

- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` against a provisioned guest
- **THEN** the flow (a) builds or reuses the dated resolver image, (b) loads it on the guest via an image archive, (c) renders `/etc/radiobox/resolver.env` if changed, and (d) restarts `radiobox-resolver.service` only when resolver inputs changed
- **AND** completes successfully against a verifier-passing guest
- **AND** the post-restart `/health` reports the new build's identifier (commit SHA or build timestamp)

#### Scenario: Restart picks up the new image

- **WHEN** the resolver update flow completes
- **THEN** `podman inspect radiobox-resolver --format '{{.Image}}'` reports the new image's digest
- **AND** `GET /health` from the laptop's orchestrator path reports the post-upgrade resolver process

### Requirement: Restarts leave no orphan processes or containers

The Quadlet-generated `radiobox-resolver.service` SHALL guarantee that a restart leaves no stale processes from the prior instance holding port 3000 inside `bbc`, and no leaked stopped containers on the host. The Quadlet unit SHALL force-remove any prior container with the same name before starting.

#### Scenario: Restart after a clean stop

- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** the prior container is stopped and removed
- **AND** the new container starts and binds port 3000 inside `bbc` on its first attempt
- **AND** `podman ps -a --filter name=radiobox-resolver` shows exactly one container

#### Scenario: Restart with a pre-existing orphan listener inside bbc

- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **AND** a stale process inside `bbc` is holding port 3000
- **THEN** the unit's start-up either terminates the orphan or fails fast with a clear error
- **AND** the failure mode is observable in `journalctl -u radiobox-resolver.service`

### Requirement: Verifier covers resolver presence, reachability, and a smoke /resolve

`deploy/satellite/verify.sh` SHALL include probes that assert (a) `/etc/containers/systemd/radiobox-resolver.container` is present and Quadlet-sourced, (b) `radiobox-resolver.service` is active, (c) `/health` on `127.0.0.1:3000` from the guest's root netns returns 200, and (d) `POST /resolve { kind: "live_radio", name: "radio4" }` returns HTTP 200 with `tier: "tier2"` and a non-empty `stream_url`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** all four resolver probes report PASS

#### Scenario: Verifier fails loudly when the resolver is missing or unreachable

- **WHEN** the resolver Quadlet source is absent, the unit is inactive, or `/resolve` returns a non-2xx
- **THEN** the verifier reports the failing probe and points at `journalctl -u radiobox-resolver.service -n 50` and `podman logs radiobox-resolver`
- **AND** exits non-zero

### Requirement: Resolver image bundles mpv

The resolver image SHALL include the `mpv` binary on `$PATH`. The Containerfile SHALL install it via the distribution's package manager (`apt-get install -y mpv` for the bookworm-slim base) and SHALL fail the build if `mpv --version` returns non-zero in the final stage. The bundled mpv version SHALL be documented in the Containerfile comment header.

#### Scenario: Image build verifies mpv is on PATH

- **WHEN** the resolver image-delivery tasks run during the update flow
- **THEN** an intermediate build step runs `mpv --version` inside the runtime stage
- **AND** the build fails if the command exits non-zero or the binary is missing
- **AND** the resulting image runs `command -v mpv` to a non-empty path

#### Scenario: Image size delta from mpv is documented

- **WHEN** an operator inspects the image with `podman image inspect`
- **THEN** the compressed size has grown relative to the slice-6 image by the documented mpv-package delta (~30–60MB)
- **AND** the change is recorded in the Containerfile's leading comment block

### Requirement: Resolver Quadlet exposes /dev/snd to the container

The resolver Quadlet template (`deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2`) SHALL declare `AddDevice=/dev/snd` so mpv inside the resolver process can drive the host's ALSA Sink (when one exists). The provisioner SHALL render this directive into the deployed unit on every guest.

The Jinja2 template under `quadlet_install/templates/` is the sole source for this unit; no second copy of the Quadlet is kept elsewhere in the repository.

#### Scenario: Quadlet source declares /dev/snd passthrough

- **WHEN** an operator inspects `/etc/containers/systemd/radiobox-resolver.container` after the canonical deployment automation completes
- **THEN** the file contains an `AddDevice=/dev/snd` directive
- **AND** running `podman inspect radiobox-resolver --format '{{.HostConfig.Devices}}'` lists `/dev/snd`

#### Scenario: Resolver container can list /dev/snd entries (when host has them)

- **WHEN** the host has `/dev/snd/*` entries
- **AND** an operator runs `podman exec radiobox-resolver ls /dev/snd`
- **THEN** the listing inside the container matches the host's

#### Scenario: Resolver container starts even when host has no /dev/snd

- **WHEN** the host is a guest with no audio hardware (no `/dev/snd`, e.g. the legacy SSH target or a Lima vz profile)
- **AND** the resolver Quadlet still declares `AddDevice=/dev/snd`
- **THEN** Podman tolerates the missing device (or the provisioner conditionalises the directive based on host inspection)
- **AND** the resolver container starts successfully
- **AND** mpv operates correctly with `RADIOBOX_AUDIO_OUT=null`

### Requirement: Resolver env file declares the audio-output knob

`/etc/radiobox/resolver.env` SHALL include a `RADIOBOX_AUDIO_OUT` line. The provisioner SHALL set its value per environment: `alsa` on the qemu dev VM (per the slice-7 spike outcome — the Lima qemu guest with `audio.device: coreaudio` exposes a working `snd_hda_intel` card) and on Pi (slice 10), and `null` on guests without ALSA hardware (vz Lima, legacy SSH targets, CI). The resolver SHALL read this value and pass it through to mpv via `--ao=<value>`.

#### Scenario: Provisioner writes the audio-out env on the qemu dev VM

- **WHEN** the canonical deployment automation runs against the qemu Lima dev VM
- **THEN** `/etc/radiobox/resolver.env` contains `RADIOBOX_AUDIO_OUT=alsa`
- **AND** restarting the resolver picks up the value without a rebuild

#### Scenario: Provisioner falls back to `null` on guests without ALSA

- **WHEN** the canonical deployment automation runs against a guest with no `/dev/snd/controlC*` (vz Lima, legacy SSH target)
- **THEN** `/etc/radiobox/resolver.env` contains `RADIOBOX_AUDIO_OUT=null`
- **AND** the resolver container still starts successfully

#### Scenario: Operator can override the audio-out knob

- **WHEN** an operator edits `/etc/radiobox/resolver.env` to flip `RADIOBOX_AUDIO_OUT` between `alsa` and `null` and restarts the resolver
- **AND** (for `alsa`) the host has a working ALSA device
- **THEN** mpv uses the requested output on the next `POST /play`

### Requirement: Guest login user is in the `audio` group on qemu hosts

On qemu Lima guests where ALSA is the playback target, the bootstrap flow (`deploy/vm/bootstrap_lima_vm.py` plus the deployment automation) SHALL ensure the guest login user can access the `audio` group. Without this, `/dev/snd/*`'s default `root:audio crw-rw----` permissions cause `mpv --ao=alsa` to fail with "cannot find card '0'" even though the kernel exposes the device.

#### Scenario: Bootstrap adds the login user to `audio`

- **WHEN** `deploy/vm/bootstrap_lima_vm.py` runs with `VM_TYPE=qemu`
- **THEN** the guest login user is a member of the `audio` group (`id` reports `audio` among supplementary groups in any new SSH session)
- **AND** the user can run `aplay -l` and see the host's audio cards without `sudo`

### Requirement: Verifier covers the playback surface

`deploy/satellite/verify.sh` SHALL include probes that assert (a) mpv is present in the resolver image, (b) `/dev/snd` is mounted into the resolver container, (c) `POST /play { kind: "live_radio", name: "radio4" }` returns HTTP 200 with `state: "playing"` and no `stream_url` field, (d) `GET /state` after `/play` reports `state: "playing"`, (e) `POST /pause` transitions state to `paused`, and (f) `POST /stop` transitions state to `idle`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** all six playback probes report PASS

#### Scenario: Verifier fails when mpv is missing from the image

- **WHEN** the resolver image was built without mpv (regression)
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** the probe asserting `podman exec radiobox-resolver command -v mpv` fails
- **AND** the failure message points at `resolver/Containerfile`

#### Scenario: Verifier fails when /play returns a stream_url

- **WHEN** a regression causes `/play` to expose `stream_url` in its response body
- **THEN** the verifier's `/play` probe fails on the no-`stream_url` assertion
- **AND** the failure message names the regression

### Requirement: Resolver container mounts the programmes-index snapshot from the host

The resolver container SHALL mount the programmes-index snapshot file (`programmes-index-snapshot.json`) from a host path so the last good `/programmes` A–Z crawl survives container restarts (the unit's `ExecStartPre podman rm -f` destroys the writable layer on every start). The mount path inside the container SHALL match the path the resolver reads via the `RADIOBOX_PROGRAMMES_SNAPSHOT_PATH` env var (default `/app/programmes-index-snapshot.json`). Provisioning SHALL seed the host file as an empty file before the unit starts (so podman bind-mounts a file, not a directory); the seed SHALL be empty — not valid JSON — so a never-written snapshot is reported as `source: empty`, not as a 0-entry index.

Unlike the podcast catalog, which is one HTTP request to re-fetch, the programmes index is built from a crawl of roughly 523 `/programmes` A–Z pages. Losing it on every restart means every deploy re-triggers that full cold crawl, hammering the BBC from an IP already shared with the podcast-directory fetch and the Tier 3 browser search.

#### Scenario: Programmes index survives a restart with the crawl unavailable

- **WHEN** a prior resolver start crawled the `/programmes` A–Z index successfully (writing the snapshot through the mount)
- **AND** the resolver is restarted while `bbc.co.uk` is unreachable
- **THEN** startup logs report the index warmed from the prior snapshot with the full prior entry count
- **AND** the resolver does not re-trigger a full cold crawl before serving requests

#### Scenario: Virgin host reports an honest empty index and re-crawls in the background

- **WHEN** a freshly provisioned host starts the resolver with only the seeded-empty snapshot present
- **THEN** startup logs report `source: empty` for the programmes index — not `source: snapshot`
- **AND** the resolver schedules a fresh background crawl to populate it

### Requirement: BBC session material is never tracked in version control

BBC session material — browser profiles (e.g. Chromium user-data directories),
cookie stores, saved-login databases, and captured storage state
(`bbc-storage-state*.json`) — SHALL NOT be tracked in the repository. The repo
SHALL carry an automated guard, run as part of `make test-local`, that fails
when any tracked path matches a known browser-profile or session-artifact
pattern.

#### Scenario: Guard rejects a tracked browser profile

- **WHEN** a change adds a file under a Chromium profile directory (such as
  `resolver/.bbc-profile/Default/Cookies`) to version control
- **THEN** `make test-local` fails, naming the offending tracked path and the
  pattern it matched

#### Scenario: Guard rejects tracked storage state

- **WHEN** a change adds `bbc-storage-state.json` (or any
  `bbc-storage-state*.json`) to version control
- **THEN** `make test-local` fails, naming the offending tracked path

#### Scenario: Clean tree passes

- **WHEN** no tracked path matches a session-artifact pattern
- **THEN** the guard exits successfully and adds no meaningful time to
  `make test-local`
