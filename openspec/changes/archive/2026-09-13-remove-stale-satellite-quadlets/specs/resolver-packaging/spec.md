## MODIFIED Requirements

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
