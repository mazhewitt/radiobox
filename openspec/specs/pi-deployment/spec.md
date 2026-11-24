# pi-deployment Specification

## Purpose

Defines the Raspberry Pi 5 satellite as a supported deployment target for the full Radiobox container stack. The Pi mirrors the UTM VM operationally — same Ansible role chain, same arm64 image build pipeline, same Quadlet templates — with only host-specific configuration differing (USB audio passthrough, audio-tee daemon, Mac-Studio-hosted Ollama as the sole off-Pi runtime dependency).

## Requirements

### Requirement: Pi runs the full Radiobox container stack

The system SHALL deploy the Radiobox container stack on the Pi 5 satellite using the same Ansible roles, Quadlet templates, and arm64 image build pipeline as on the dev VM (VMware Fusion, `laptop_vms`). On the Pi, the stack comprises the seven containers shared with UTM (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword, whatsapp) plus, gated by `pipewire_enabled`: the `radiobox-pipewire` container (PipeWire + WirePlumber, owns the XVF3800 card, exposes the `kitchen` XVF-DAC sink and a `living_room` pipe-sink), and the `radiobox-airplay` sidecar (a `pyatv` AirPlay-2 sender that reads the pipe-sink FIFO and streams to the Onkyo, plus eISCP wake). The former `radiobox-audio-tee` container is removed (decommission record: the archived `pipewire-airplay-zones` change). The `kitchen` zone is **Pi-only** — it needs the physical XVF3800 DAC, which UTM lacks. The `living_room` AirPlay path needs only same-subnet mDNS to the Onkyo, and the UTM VM is bridged onto the Onkyo's `192.168.2.x` subnet, so the live AirPlay path IS validatable on UTM (live FIFO → Onkyo confirmed audible from UTM, 2026-06-09) — UTM is not restricted to mocked zone logic. By default UTM deploys with `pipewire_enabled: false` (the zone feature is opt-in), but it can be enabled on UTM to exercise the real living-room path. No Pi-specific container images, roles, or Quadlets SHALL exist; the PipeWire + airplay containers' deploy SHALL be gated by the single `pipewire_enabled` host_var (true on the Pi, default false elsewhere).

#### Scenario: PipeWire container active on the Pi

- **WHEN** `make deploy-pi` completes successfully with `pipewire_enabled: true`
- **THEN** `systemctl is-active radiobox-pipewire` returns `active` on the Pi
- **AND** the PipeWire graph exposes both the `kitchen` and `living_room` sinks

#### Scenario: Audio-tee container is gone

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl status radiobox-audio-tee.service` reports the unit as `not-found` (the container and its Quadlet are removed)
- **AND** no `snd-aloop` auto-load configuration remains (`/etc/modules-load.d/snd-aloop.conf` and `/etc/modprobe.d/snd-aloop.conf` are absent), so no `snd-aloop` module is loaded for audio routing after the next boot (a module left loaded by a pre-cutover deploy is not unloaded by the deploy itself)

#### Scenario: Core seven containers active on the Pi

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp` returns `active` for all seven on the Pi

#### Scenario: PipeWire container conditional-out on the UTM VM by default

- **WHEN** `make deploy-utm` completes successfully on a host with `pipewire_enabled: false`
- **THEN** `systemctl status radiobox-pipewire.service` reports the unit as `not-found` or `inactive (disabled)`

#### Scenario: living_room AirPlay path runs on any host sharing the Onkyo's subnet

- **WHEN** the stack is up with `pipewire_enabled: true` on a host bridged onto the Onkyo's `192.168.2.x` subnet (the Pi, or the UTM VM)
- **THEN** the `radiobox-airplay` (pyatv) sidecar discovers the Onkyo via mDNS on the shared subnet
- **AND** content set to the `living_room` zone is audible on the real Onkyo (woken via eISCP if in standby)
- **AND** the same path IS exercisable from UTM (same subnet as the Onkyo); only the `kitchen` zone is Pi-only, requiring the physical XVF3800 DAC

#### Scenario: Pi reuses unchanged Ansible roles

- **WHEN** the bootstrap playbook runs against the `pi` host group
- **THEN** the role chain executed is identical to the dev VM (`laptop_vms`) target (`base_packages`, `podman_systemd`, `nm_podman_unmanaged`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`), with `nm_podman_unmanaged` self-skipping on hosts without NetworkManager
- **AND** no role in that chain contains a `when: inventory_hostname == 'radiobox-pi'` style branch (Pi-specific behaviour is driven by host_vars such as `pipewire_enabled`)
- **AND** the PipeWire container is added to the deploy via the same `quadlet_install` role and `image_delivery` source-rev path mapping as the shared containers, gated only by `pipewire_enabled`

### Requirement: USB audio device is passed through to the PipeWire container

The system SHALL detect `/dev/snd` on the Pi at deploy time and configure the `radiobox-pipewire` Quadlet to expose it via `AddDevice=/dev/snd` and `GroupAdd=audio`, with `--cap-add=SYS_NICE` and rtprio ulimits so PipeWire can acquire real-time scheduling (otherwise silently dropped in a container). This SHALL use the existing `image_delivery` role's auto-detection mechanism without additional Pi-specific logic. The `radiobox-pipewire` container SHALL be the sole owner of the XVF3800 card and SHALL open it on startup; producer containers (resolver, librespot, piper, wakeword) SHALL reach audio only via the shared PipeWire socket, not via direct `/dev/snd` access. No container SHALL require host-side ALSA `dmix`/`snd-aloop` configuration to function.

#### Scenario: PipeWire container owns the card with RT scheduling

- **WHEN** `make deploy-pi` completes with `pipewire_enabled: true`
- **THEN** the `radiobox-pipewire` container has `/dev/snd` passed through and `SYS_NICE` plus rtprio limits set
- **AND** `podman exec radiobox-pipewire wpctl status` shows the XVF3800 as an opened ALSA device

#### Scenario: Producers have no direct /dev/snd

- **WHEN** the stack is up with `pipewire_enabled: true`
- **THEN** the resolver, librespot, piper, and wakeword containers reach audio via the PipeWire socket volume (no `AddDevice=/dev/snd` on them)
- **AND** they require no host-side `asound.conf` dmix/aloop entries

### Requirement: PipeWire socket is shared to all audio producer containers

The `radiobox-pipewire` container SHALL publish its runtime socket directory on a shared named volume mounted read-write by every audio producer — the resolver (mpv), librespot, piper, and the wakeword/satellite container (earcon, canned ack, chime, plus wakeword capture). Those client containers SHALL set the PipeWire/PulseAudio environment (`PIPEWIRE_RUNTIME_DIR` / `PULSE_SERVER`) to connect to the shared socket, mirroring the existing shared-`/etc/asound.conf` pattern. Because the transport is a Unix domain socket on a shared volume (not SysV SHM), `--ipc=host` SHALL NOT be required for the PipeWire socket.

Producer images SHALL carry the PipeWire client tools they actually use. In particular the **resolver** image SHALL include `pw-dump`, `pw-metadata`, and `wpctl` — the zone controller shells `pw-dump`/`pw-metadata <stream> target.object <sink>` to list sinks and live-retarget content nodes; without these binaries the controller cannot discover or move streams even with the socket mounted.

#### Scenario: All producers reach the graph through the shared socket

- **WHEN** the Pi stack is up with `pipewire_enabled: true`
- **THEN** `podman exec radiobox-resolver wpctl status` lists both the `kitchen` and `living_room` sinks
- **AND** `podman exec radiobox-piper wpctl status` reaches the PipeWire graph (TTS pins to `kitchen`)
- **AND** content played from the resolver/librespot is audible on the active zone's sink and voice feedback from piper/wakeword is audible on the kitchen sink (operator-verified)

#### Scenario: Wakeword capture runs through PipeWire without breaking detection

- **WHEN** the PipeWire container is running and music plays on the `kitchen` zone
- **THEN** the wakeword container captures from the XVF via the PipeWire capture node
- **AND** `radiobox-wakeword.service` stays active and continues detecting the wake word over music (XVF hardware AEC preserved)

### Requirement: The resolver is wired as a PipeWire client and can reach the AirPlay sidecar

When `pipewire_enabled`, the deploy SHALL render the resolver into PipeWire mode and give it a working path to both the PipeWire graph and the AirPlay sidecar. Specifically:

- `env_rendering` SHALL set `RADIOBOX_AUDIO_OUT=pipewire` for the resolver when `pipewire_enabled` (so `createPipeWireController()` is constructed and mpv uses `--ao=pipewire`). The existing `/dev/snd`-based detection (alsa/null) applies only when `pipewire_enabled` is false; the detection SHALL NOT silently leave the resolver on `alsa` while PipeWire is enabled.
- The resolver SHALL be configured with `RADIOBOX_AIRPLAY_SIDECAR_URL` pointing at an address reachable **from the gluetun network namespace** the resolver runs in. The sidecar listens on the host network (default `:8730`); the resolver's netns loopback is NOT the host, so the default `127.0.0.1:8730` SHALL NOT be relied on across the namespace boundary.

When `pipewire_enabled` is false, the resolver SHALL remain on the existing ALSA/null path with no zone controller (the feature is inert), exactly as today.

#### Scenario: Resolver runs in PipeWire mode when enabled

- **WHEN** the stack is deployed with `pipewire_enabled: true`
- **THEN** the resolver container's `RADIOBOX_AUDIO_OUT` is `pipewire` (not `alsa`)
- **AND** a `GET /output/zone` reflects a live PipeWire-backed zone (not a `pipewire_unavailable` / no-controller state)

#### Scenario: Resolver reaches the sidecar across the netns

- **WHEN** the stack is up with `pipewire_enabled: true` and the Onkyo is reachable
- **AND** a client POSTs `{ "zone": "living_room" }` to the resolver's `/output/zone`
- **THEN** the resolver reaches the airplay sidecar (via `RADIOBOX_AIRPLAY_SIDECAR_URL`) to start the session and retarget content
- **AND** the switch does not fail due to the sidecar being unreachable from the resolver's namespace

### Requirement: Pi orchestrator reaches Ollama on the Mac Studio
The Pi orchestrator SHALL call out to the Ollama instance on the Mac Studio (the only remote runtime dependency). No other Radiobox service SHALL run off-Pi.

#### Scenario: Orchestrator config points at Mac Studio Ollama
- **WHEN** the deploy has rendered `/etc/radiobox/orchestrator.env` on the Pi
- **THEN** `OLLAMA_BASE_URL` resolves to the Mac Studio LAN IP (`192.168.1.117:11434` or the operator's overriding host_var)
- **AND** `curl -s $OLLAMA_BASE_URL/api/tags` from the Pi returns a 200 response listing installed models

#### Scenario: Pi has no dependency on the UTM VM at runtime
- **WHEN** the UTM VM is shut down
- **THEN** all Pi containers continue running and `bash deploy/satellite/health-check.sh` against the Pi reports `healthy`

### Requirement: Operator workflow on the Pi parallels the UTM workflow

The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`. `make verify-pi` SHALL be a read-only health check. It SHALL exit non-zero if the Pi-specific audio loop, idempotency, or post-reboot health checks fail. It SHALL NOT restart any Radiobox service, start, pause, stop or duck playback, speak audio, or write mixer state.

The following probes have side effects and SHALL run only when `RADIOBOX_VERIFY_INVASIVE=1` is set:
- the Gluetun restart and its netns/CDP/orphan-container recovery checks;
- the fixture-mode wake round-trip that rewrites `wakeword.env` and restarts the wakeword service;
- the resolver `/play` smoke and the pause/stop transition;
- the orchestrator `POST /listening/start` pause envelope;
- the Piper `/speak` smoke;
- the XVF synthetic re-add event that restarts `radiobox-pipewire`;
- the XVF decoy PCM write and its restore.

`make verify-pi-full` / `make verify-vm-full` (`-e verify_invasive=true`), the post-deploy verify run and the VM e2e gate set the flag. A bare run SHALL report each of those probes as a pass marked skipped, naming the flag.

The state checks SHALL run natively in the verification role before `verify.sh`'s behaviour probes. These are unit activity, health endpoint shapes, rendered env and Quadlet files, container network and device config, netns topology, and the XVF install and firmware rate. Ports and the XVF USB id SHALL come from the same group_vars the verify manifest is rendered from. The PipeWire engine and AirPlay sidecar checks SHALL apply only under `pipewire_enabled`. The wakeword unit SHALL be required to be active only when `RADIOBOX_WAKE_ENABLED=true`.

#### Scenario: deploy-pi is idempotent

- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo

- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password

#### Scenario: verify-pi covers the audio loop end-to-end

- **WHEN** `make verify-pi` runs against a Pi with USB audio attached
- **THEN** the playbook asserts the wakeword container sees its configured capture device
- **AND** asserts the `audio` GID is present in `podman inspect radiobox-wakeword`
- **AND** asserts Piper `/health` is ready, with no ALSA slave errors in the journal
- **AND** no Radiobox service is restarted, and nothing plays, speaks, ducks or writes the mixer: the invasive probes report `PASS … skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)`
- **AND** the playbook exits 0 only if every non-skipped assertion passes

#### Scenario: verify-pi-full proves recovery end-to-end

- **WHEN** `make verify-pi-full` (or the post-deploy verify run, or the VM e2e gate) runs
- **THEN** every assertion of the read-only run is made
- **AND** `radiobox-gluetun` is force-restarted and the bbc netns rebinds, CDP recovers and exactly one Chromium container remains
- **AND** `/play` starts playback, and pause then stop return the resolver to idle
- **AND** `POST /listening/start` returns the pause envelope
- **AND** a `POST /speak` to piper returns a 2xx response
- **AND** on an XVF host, a synthetic re-add event restarts the PipeWire engine and restores the PCM baseline from a decoy level
- **AND** a wake-detection fixture is exercised and the orchestrator records a span entry through to `voice.intent`
- **AND** the playbook exits 0 only if all assertions pass

#### Scenario: Containers come back healthy after Pi reboot
- **WHEN** the Pi is rebooted and the boot completes
- **THEN** within 90 seconds, `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword` reports `active` for all six
- **AND** `make verify-pi` from the laptop subsequently exits 0

### Requirement: WhatsApp bridge container persists session state across restarts

The `radiobox-whatsapp` Quadlet SHALL mount a persistent named volume `radiobox-whatsapp-data` at the bridge's session-state path inside the container. Container restarts, image updates, and routine `systemctl restart` operations SHALL NOT cause the bridge to lose its WhatsApp Web pairing — only an explicit `podman volume rm radiobox-whatsapp-data` (or equivalent) SHALL force a fresh QR-pair ceremony.

#### Scenario: Session survives a container restart

- **GIVEN** the bridge is paired and authenticated to the dedicated Jarvis iPhone
- **WHEN** an operator runs `systemctl restart radiobox-whatsapp.service`
- **THEN** the bridge resumes its existing WhatsApp session within 30 seconds without prompting for a QR scan
- **AND** an immediate `add_to_shopping_list` call succeeds without manual intervention

#### Scenario: Session survives an image update

- **GIVEN** the bridge is paired and authenticated
- **WHEN** `make deploy-pi` rolls a new image SHA for `radiobox-whatsapp`
- **AND** the new container starts
- **THEN** the bridge resumes the existing session from the named volume
- **AND** no QR scan is required

#### Scenario: Volume removal forces re-pair

- **GIVEN** the bridge is paired and authenticated
- **WHEN** an operator runs `podman volume rm radiobox-whatsapp-data` and restarts the service
- **THEN** the bridge logs a fresh QR code and waits for pairing
- **AND** `add_to_shopping_list` calls fail with `whatsapp_unreachable` until the operator scans the QR with the Jarvis iPhone

### Requirement: WhatsApp group JID is per-host configurable

The system SHALL render the orchestrator's `RADIOBOX_SHOPPING_LIST_GROUP_JID` env var from a per-host Ansible variable, with no hostname-conditional branches in role tasks or templates. The Pi inventory SHALL set this to the production family group JID; the UTM inventory SHALL set it to a separate Jarvis-dev test group JID.

#### Scenario: Per-host JID values are rendered into the orchestrator env file

- **WHEN** `make deploy-pi` runs against a Pi host with `radiobox_shopping_list_group_jid` set in its host_vars
- **THEN** `/etc/radiobox/orchestrator.env` on the Pi contains `RADIOBOX_SHOPPING_LIST_GROUP_JID=<value>` matching the host_vars
- **AND** the same playbook run against UTM with a *different* host_var value renders UTM's env file with UTM's JID
- **AND** neither rendered file contains the other host's JID

#### Scenario: Missing JID host_var is detected at deploy time

- **WHEN** `make deploy-pi` runs against a host whose host_vars do NOT define `radiobox_shopping_list_group_jid`
- **THEN** the playbook fails with a clear error during the env-rendering phase
- **AND** no orchestrator env file is written
- **AND** no service restart is attempted

### Requirement: WhatsApp bridge runs without VPN attachment

The `radiobox-whatsapp` Quadlet SHALL connect to the host network directly (or to the standard inter-container network), NOT through the gluetun VPN container. WhatsApp Web is geo-neutral and routing it through the UK VPN is unnecessary; routing it through gluetun would couple bridge availability to VPN session health, which would compound failure modes.

#### Scenario: Bridge does not depend on gluetun

- **WHEN** the gluetun service is stopped on the Pi
- **THEN** `systemctl is-active radiobox-whatsapp.service` reports `active`
- **AND** an `add_to_shopping_list` call succeeds (assuming the bridge is paired and the public internet is reachable)
- **AND** the bridge's Quadlet does NOT include a `Network=container:gluetun` directive

### Requirement: Pi exposes a dedicated audio path for the timer chime

The system SHALL play the timer chime through PipeWire as a voice-feedback stream pinned to the `kitchen` sink (see capability `speaker-zones`), so the chime is always audible on the kitchen speaker regardless of the active content zone and never falls back to HDMI. The chime producer (the wakeword/satellite container) SHALL connect to the shared PipeWire socket and play the chime WAV with the voice-feedback stream property (`media.role=Notification` and/or the dedicated `application.name`) that the WirePlumber rule pins to `kitchen`. The chime SHALL NOT depend on an ALSA `dmix`/`snd-aloop` alias or `--ipc=host`.

#### Scenario: Chime plays on the kitchen sink, not HDMI

- **WHEN** the orchestrator triggers a chime via the satellite
- **THEN** the chime is audible on the `kitchen` (XVF → A10) sink via PipeWire
- **AND** the chime is NOT audible on HDMI and `journalctl -u radiobox-wakeword.service` shows no device-fallback warnings

#### Scenario: Chime stays in the kitchen while content is on the living room

- **WHEN** content is playing on the `living_room` zone and a chime fires
- **THEN** the chime plays on the `kitchen` sink (WirePlumber voice-feedback pin)
- **AND** the living-room content is unaffected

### Requirement: Chime WAV assets are baked into the satellite image

The satellite container image SHALL contain the chime WAV file(s) at a known path (e.g. `/usr/share/radiobox/chimes/`). The image build SHALL include at minimum a single `timer-fire.wav` chime asset. The chime WAV SHALL be selected from a small set of operator-configurable options at deploy time (env var `RADIOBOX_CHIME_FILE`).

#### Scenario: Chime WAV is present in the satellite container

- **WHEN** the satellite container is running on the Pi
- **THEN** `podman exec radiobox-wakeword ls /usr/share/radiobox/chimes/` lists at least one `.wav` file
- **AND** the file referenced by `RADIOBOX_CHIME_FILE` exists at that path

### Requirement: Image cache on the target is bounded after every successful deploy

The system SHALL bound `/var/cache/radiobox/images/` on every deploy target to at most `radiobox_image_cache_keep` tarballs per service (default 2 — current plus one rollback). Pruning SHALL occur after the new image is verified loaded into Podman for that service, never before. Targets SHALL include the Pi 5 satellite and the UTM dev VM; no host-specific branching SHALL gate the retention behaviour.

Pruning SHALL be ordered explicitly per service: the handler file SHALL declare the `prune <service> tarballs` listeners before the `restart <service>` handler so the end-of-play flush fires them in the order `Load → Prune → Restart`. If `podman load` for a service fails, the corresponding prune listeners SHALL NOT fire, preserving older tarballs as a recovery surface.

The `image_delivery` role SHALL NOT call `meta: flush_handlers` mid-play — restart handlers from `image_delivery` and `quadlet_install` share names, and an early flush would attempt `systemctl restart radiobox-<service>` before `quadlet_install` has installed the unit files. The end-of-play flush is sufficient because `env_rendering`, `quadlet_install`, and `service_lifecycle` produce no disk pressure that would defeat a post-role prune.

The image-tag scheme (`<git-short-sha>` for clean trees, `<git-short-sha>-dirty-<epoch>` for dirty trees) and the per-tag tarball layout under `/var/cache/radiobox/images/` SHALL be unchanged. Only the lifetime of older tarballs changes.

#### Scenario: First deploy after the change drains the backlog

- **GIVEN** the Pi already carries more than 2 historical tarballs per service in `/var/cache/radiobox/images/` from prior dirty-tagged deploys
- **WHEN** `make deploy-pi` completes successfully against a working tree whose `<git-short-sha>-dirty-<epoch>` is new (so every service's `load` handler fires)
- **THEN** `ls /var/cache/radiobox/images/` lists at most 2 tarballs per service
- **AND** the deploy log shows one `prune <service> tarballs` line per service, listing the kept and removed tarballs

#### Scenario: Idempotent deploy does not prune

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged, clean (fully committed) working tree
- **THEN** the second run's PLAY RECAP shows `changed=0` for the `image_delivery` role
- **AND** no `prune <service> tarballs` handler fires on the second run
- **AND** `/var/cache/radiobox/images/` is byte-identical between the two runs

(A dirty tree is not idempotent by design: each run gives a dirty service a new `<sha>-dirty-<epoch>` tag, so its image is re-shipped and its older tarballs are pruned.)

#### Scenario: Load failure preserves rollback tarballs

- **GIVEN** the `load <service> image` handler for some service fails (e.g. tarball corruption, podman daemon transient error)
- **WHEN** the deploy continues through the rest of the `image_delivery` role
- **THEN** the corresponding `prune <service> tarballs` handler does NOT fire for that service
- **AND** the prior tarballs for that service remain in `/var/cache/radiobox/images/` and are loadable
- **AND** prune handlers for unrelated services that loaded successfully still fire

#### Scenario: Recovery after a transient load failure

- **GIVEN** a prior deploy left a service's load failed and its older tarballs intact
- **WHEN** the next `make deploy-pi` runs against a working tree that changes that service's tag and the load now succeeds
- **THEN** the prune handler for that service fires
- **AND** the tarball count for that service settles to `radiobox_image_cache_keep` (default 2)
- **AND** no transient inflation of `/var/cache/radiobox/images/` persists beyond one successful deploy

#### Scenario: Retention bound is configurable

- **GIVEN** `radiobox_image_cache_keep: 3` is set in `group_vars/all.yml` (or via `-e`)
- **WHEN** `make deploy-pi` completes successfully
- **THEN** each service retains at most 3 tarballs in `/var/cache/radiobox/images/`
- **AND** the same value bounds the loaded image store (see "The loaded image store on the target is bounded after every successful deploy"); no other role behaviour changes

#### Scenario: Retention is host-agnostic

- **WHEN** the `image_delivery` role runs against the UTM target with the same `radiobox_image_cache_keep` value
- **THEN** `/var/cache/radiobox/images/` on the UTM is bounded to the same number of tarballs per service as on the Pi
- **AND** the role contains no `when: inventory_hostname == 'radiobox-pi'` style branching for the retention step

### Requirement: The loaded image store on the target is bounded after every successful deploy

Bounding the tarball cache is not sufficient. The images those tarballs are *loaded into* accumulate in the container runtime's storage and are never reclaimed by tarball retention, so every deploy adds its images permanently. The system SHALL additionally bound the loaded image store to at most `radiobox_image_cache_keep` images per Radiobox image repository, matching the tarball policy.

Pruning SHALL occur only after the services have restarted onto their new images, so an image delivered by the same deploy is never a removal candidate. An image backing a running container SHALL NOT be removed. Third-party images the deploy does not build (the VPN, Connect-receiver and log-shipper images) SHALL NOT be removed, since reclaiming them forces a re-pull on a target that may be offline.

Left unbounded this is not only a disk-space concern: journald enforces its free-space floor ahead of its configured retention, so a target full enough silently discards its archived journals. That destroys the on-box diagnostic history the rest of this spec assumes is present — observed on the Pi at 94% full, where a configured one-month retention was delivering a few hours.

#### Scenario: Superseded builds are reclaimed

- **GIVEN** the target carries more than `radiobox_image_cache_keep` images for a Radiobox repository
- **WHEN** a deploy completes successfully and the services restart onto their new images
- **THEN** at most `radiobox_image_cache_keep` images remain for that repository
- **AND** the deploy log reports how many images were removed

#### Scenario: A running service's image is never reclaimed

- **WHEN** the prune runs
- **THEN** no image backing a running container is removed, whatever its age
- **AND** no third-party image is removed

#### Scenario: A multi-tagged image counts once against the retention budget

- **GIVEN** one image carries several tags, so the container runtime lists it once per tag
- **WHEN** the prune decides what to keep
- **THEN** that image consumes a single retention slot
- **AND** genuinely distinct older builds are still reclaimed rather than displaced by the repeated entries

#### Scenario: The pruner itself is refreshed by a deploy that changes it

- **WHEN** a deploy changes the pruning script but delivers no new image
- **THEN** the updated script is installed on the target
- **AND** the next prune runs the updated logic

### Requirement: Image tags are per-service and content-stable

The system SHALL compute a separate revision identifier per service image, derived from the git history of that service's build inputs. A deploy whose source change touches only one service SHALL rebuild and re-transfer only that service's image; the other services' tarballs SHALL remain valid and SHALL be skipped at both the control-machine `creates:` guard and the target-side `copy:` checksum.

Per-service revs SHALL be computed via `git log -1 --format=%h -- <paths...>` (the last commit that touched the service's declared paths) for clean trees, and `<last-commit>-dirty-<epoch>` for trees with uncommitted changes under those paths. Other services SHALL NOT inherit the dirty suffix from an unrelated service's dirty files.

The deploy-time epoch SHALL be evaluated via `lookup('pipe', 'date +%s')` and not via `ansible_date_time.epoch`. The cached fact value violates the invariant that "the same dirty source twice produces two different tags" and is therefore not a usable source for the dirty suffix.

The path map (which files belong to which service's build inputs) SHALL live in `deploy/ansible/roles/image_delivery/vars/main.yml` and SHALL fully cover each service's `podman build` context (Containerfile + source + build-arg-referenced files). Path-map drift SHALL be the only failure mode by which an unchanged-looking image silently masks a real source change; the `verify` role SHALL include an explicit assertion that the locally-tagged image's rev matches `git log -1 -- <paths>` for that service at the current HEAD.

The image-tag layout SHALL remain `<service-prefix>-<rev>` (e.g. `debian-trixie-a1b2c3d`, `v1.0.0-a1b2c3d`). Only the *value* of the rev placeholder changes; tarball filenames under `.cache/radiobox/images/` and `/var/cache/radiobox/images/` retain the same shape. The gluetun special case (`ghcr.io/qdm12/gluetun:vX.Y.Z`) is preserved unchanged.

For services that combine an operator-controlled upstream pin with local patches (today: `whatsapp`), the resolved image tag SHALL include BOTH the upstream pin AND a local-tree component derived from `git log -1 --format=%h -- <service-paths>`, so that a committed change touching the service's paths always changes the tag. The dirty suffix continues to participate as a third segment for uncommitted iteration. Concretely for `whatsapp` the tag layout is `v0.2.0-<bridge-sha-short>-<local-rev>[-dirty-<epoch>]`, where the upstream pin (`whatsapp_bridge_commit_sha`) SHALL be stored in `deploy/whatsapp/upstream.yml` (loaded by the role) so that bumping the pin is itself a commit touching `deploy/whatsapp/**` and therefore advances the `<local-rev>` segment. The previous tag shape `v0.2.0-<bridge-sha-short>[-dirty-<epoch>]` (upstream pin plus dirty suffix only) SHALL NOT be reachable, because under it a committed local patch resolves to the same tag as the pre-patch build and silently reuses the cached tarball.

The `image_delivery` role SHALL emit an end-of-deploy summary listing each service's resolved tag and whether the tarball was transferred this run (`built`) or already-present on the target (`reused`). The summary runs on the success path; partial-failure diagnostics remain the responsibility of PLAY RECAP and the failed-task output.

#### Scenario: A single-service commit rebuilds only that service

- **GIVEN** the working tree is clean and the previous deploy is on the Pi with every per-service image (`chromium`, `resolver`, `orchestrator`, `piper`, `wakeword`, `pipewire`, `airplay`, `whatsapp`) built from commit `A`
- **WHEN** the next commit modifies only `crates/radiobox-orchestrator/src/main.rs` (giving HEAD a new short SHA `B`)
- **AND** `make deploy-pi` runs
- **THEN** the end-of-deploy summary shows `orchestrator tag=debian-bookworm-B action=built` and the other seven services as `action=reused` (on a host with `pipewire_enabled: false`, `pipewire` and `airplay` instead show `action=skipped (pipewire_enabled=false)`)
- **AND** the Ansible `Copy <service> image archive to target` task is `changed=true` only for orchestrator
- **AND** the PLAY RECAP for the `image_delivery` role shows fewer `changed=` than under the previous monorepo-wide rev scheme

#### Scenario: An idempotent deploy reuses every tarball

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged working tree
- **THEN** the second run shows all eight services (`chromium`, `resolver`, `orchestrator`, `piper`, `wakeword`, `pipewire`, `airplay`, `whatsapp`) as `action=reused` in the summary (on a host with `pipewire_enabled: false`, `pipewire` and `airplay` instead show `action=skipped (pipewire_enabled=false)`)
- **AND** the Ansible PLAY RECAP shows `changed=0` for the `image_delivery` role
- **AND** no `load <service> image` handler fires on the second run

#### Scenario: Per-service dirty isolates the dirty suffix

- **GIVEN** the working tree is dirty only under `satellite/`
- **WHEN** `image_delivery` runs
- **THEN** `wakeword_source_rev` resolves to `<last-commit-touching-satellite>-dirty-<epoch>`
- **AND** the other services' revs are bare short SHAs with no `-dirty-` suffix
- **AND** the next deploy with the same working tree state produces a *different* `wakeword_source_rev` (because epoch advances) and the same revs for the other services

#### Scenario: Cached `ansible_date_time.epoch` does not stale the dirty tag

- **GIVEN** an Ansible fact cache that is less than 1 hour old
- **WHEN** two consecutive dirty deploys run within that hour from the same dirty source content
- **THEN** the two deploys produce two *different* `-dirty-<epoch>` suffixes
- **AND** the second deploy's `creates:` guard correctly invalidates the prior tarball and the new source ships to the target

#### Scenario: First commit on a new service path falls back to HEAD

- **GIVEN** a service's path map points at a directory whose first commit is HEAD itself (newly added in this commit)
- **WHEN** `image_delivery` runs
- **THEN** the service's rev resolves to `git rev-parse --short HEAD` (not empty, not `dirty-only`)
- **AND** the build and tarball name are well-formed

#### Scenario: End-of-deploy summary lists each service's action

- **WHEN** `image_delivery` runs to completion
- **THEN** the play log contains one summary line per service of the form `<service> tag=<resolved-tag> action=<built|reused>`
- **AND** the operator can identify which services were transferred this run from a single block of the log without diffing the full PLAY RECAP

#### Scenario: Committing a whatsapp local patch always rebuilds the whatsapp image

- **GIVEN** the working tree is clean and the previous deploy is on the Pi at `whatsapp tag=v0.2.0-<bridge-short>-<commit-A>`
- **WHEN** a commit is made that modifies only `deploy/whatsapp/patches/radiobox_inbound.go` (giving HEAD a new short SHA `commit-B`)
- **AND** `make deploy-pi` runs
- **THEN** the end-of-deploy summary shows `whatsapp tag=v0.2.0-<bridge-short>-<commit-B> action=built`
- **AND** the resulting cached tarball under `.cache/radiobox/images/` and `/var/cache/radiobox/images/` is `radiobox-whatsapp-v0.2.0-<bridge-short>-<commit-B>.tar`
- **AND** `podman exec radiobox-whatsapp grep -aoc radiobox /usr/local/bin/whatsapp-bridge` returns greater than 0 (the patch's introduced symbols are present in the running binary)

#### Scenario: Bumping the upstream whatsapp bridge pin changes the tag

- **GIVEN** the working tree is clean and the previous deploy is on the Pi at `whatsapp tag=v0.2.0-<old-bridge>-<commit-A>`
- **WHEN** a commit is made that updates `whatsapp_bridge_commit_sha` in `deploy/whatsapp/upstream.yml` to a new value
- **AND** `make deploy-pi` runs
- **THEN** the resolved `whatsapp_image_tag` is `v0.2.0-<new-bridge-short>-<commit-that-bumped>`
- **AND** the end-of-deploy summary shows `whatsapp tag=v0.2.0-<new-bridge-short>-<commit-that-bumped> action=built`
- **AND** the `creates:` guard does NOT find a cached tarball at the new tag and the build runs

#### Scenario: Dirty whatsapp working tree still busts the cache each deploy

- **GIVEN** the working tree carries uncommitted changes under `deploy/whatsapp/patches/`
- **WHEN** two consecutive `make deploy-pi` runs execute against the same dirty source content
- **THEN** both runs resolve `whatsapp_image_tag` to `v0.2.0-<bridge-short>-<last-commit>-dirty-<epoch>` with two *different* epoch values
- **AND** each run rebuilds the whatsapp image (the `creates:` guard does not short-circuit between the two runs)

### Requirement: Pi orchestrator runs the skill picker in hybrid mode

The Pi orchestrator container SHALL boot with the following environment variables set:

| Variable | Value |
|----------|-------|
| `RADIOBOX_SKILL_PICKER` | `1` |
| `RADIOBOX_SKILL_PICKER_KIND` | `hybrid` |
| `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` | `0.6` |

These values SHALL be sourced from `deploy/ansible/inventory/host_vars/radiobox-pi.yml` (per-host override) so the Pi does not inherit the `orchestrator.env.j2` default-OFF (`radiobox_skill_picker | default('0')`). The picker weights file (`/var/lib/radiobox/picker_weights.json`) is already baked into the orchestrator container image; no separate weights deploy step is required.

This codifies the operational contract: free-form prose that doesn't regex-claim or scoped-keyword-claim SHALL be routed to one of the four picker-advertised scoped skills (weather, bbc, timer, shopping_list) via the cheap `think:false` scoped path rather than the slow aggregator path. The aggregator continues to carry every advertised tool as the safety net per the `feedback_picker_as_overlay_not_replacement` invariant, so a picker mis-route never strands the user.

#### Scenario: Pi boots with picker enabled in hybrid mode

- **WHEN** the orchestrator container starts on the Pi after `make deploy-pi`
- **THEN** `podman exec radiobox-orchestrator env | grep '^RADIOBOX_SKILL_PICKER'` returns `RADIOBOX_SKILL_PICKER=1`, `RADIOBOX_SKILL_PICKER_KIND=hybrid`, and `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD=0.6`
- **AND** the orchestrator log emits `RADIOBOX_SKILL_PICKER=1 — unclaimed utterances routed via skill-picker` at startup

#### Scenario: Unclaimed free-form utterance is routed via the picker on the Pi

- **WHEN** the Pi orchestrator receives an utterance via `/listen` that no regex-claim or scoped-keyword-claim matches (e.g. *"find me a podcast about climate"*)
- **THEN** the activations record's `route_path` is `picker_routed`, not `aggregator_fallthrough`
- **AND** the activations record's `picker_kind` is one of `"classifier"` (classifier alone, confidence ≥ 0.6), `"classifier_fallback_llm"` (classifier below threshold, LLM picker fell back successfully), or `"llm"` (LLM-picker direct path, only when classifier weights are missing or `RADIOBOX_SKILL_PICKER_KIND=llm`)
- **AND** the `voice.intent` span emitted on that turn carries `attrs.scope = "scoped"` and `attrs.skill` equal to the picker-selected skill identifier (one of `weather`, `bbc`, `timer`, `shopping_list`)

#### Scenario: Free-form utterance via /say emits a scoped voice.intent span

- **WHEN** the Pi orchestrator receives a free-form utterance via `POST /say` with body `{"text": "find me a podcast about climate"}` (`/say` deliberately does not write activations rows — see `crates/radiobox-orchestrator/src/http.rs:444-452`)
- **THEN** the `voice.intent` span emitted on that turn carries `attrs.scope = "scoped"` and `attrs.skill` equal to the picker-selected skill identifier
- **AND** `dur_ms` on that span is consistent with the scoped (`think:false`) path (~1000 ms on `gemma4:e4b-nvfp4`), not the aggregator path (~4000 ms)

### Requirement: Hue app_key is provisioned from SOPS via Ansible

The Hue Bridge app_key SHALL be stored as a SOPS-encrypted value in the Pi inventory and rendered by Ansible to the orchestrator's app_key mount path on deploy, so that a Pi reinstall or first deploy brings Hue control up with no manual `scp`/`install` step. When the encrypted value is present, the deploy SHALL write the `{app_key, bridge_ip}` JSON file with file permissions readable by the orchestrator process (mode `0640`, root-owned). When the encrypted value is absent, the deploy SHALL NOT fail and SHALL leave any existing on-host app_key file untouched.

#### Scenario: Fresh Pi deploy provisions the app_key
- **WHEN** the operator runs the Pi deploy on a freshly imaged Pi and the SOPS inventory contains the Hue app_key value
- **THEN** Ansible renders the app_key JSON to the configured mount path with mode `0640` and the orchestrator starts with Hue control available, no manual file copy required

#### Scenario: Deploy without a configured app_key does not fail
- **WHEN** the operator runs the Pi deploy and no Hue app_key value is set in the inventory
- **THEN** the deploy completes successfully and does not overwrite or remove any existing on-host app_key file

### Requirement: Hue re-pair and rotation has tooling and a runbook

Re-pairing the Hue Bridge (after a factory reset, key revocation, or bridge replacement) SHALL be supported by an operator workflow (`make rotate-hue`) that runs the existing pairing flow and updates the SOPS-encrypted inventory entry, and by a documented runbook describing the recovery recipe. The workflow SHALL require operator confirmation before overwriting the stored key.

#### Scenario: Operator rotates the Hue key after a bridge reset
- **WHEN** the operator runs `make rotate-hue` and completes the link-button pairing
- **THEN** the tool mints a new app_key, updates the SOPS-encrypted inventory entry after confirmation, and the next deploy provisions the new key to the Pi

#### Scenario: Recovery recipe is documented
- **WHEN** an operator needs to recover Hue control and consults the runbook
- **THEN** the runbook describes the re-pair, SOPS-update, and redeploy steps without relying on conversation history

### Requirement: Provisioning makes the container the exclusive owner of the XVF3800

On hosts where the XVF3800 is present (`lsusb -d 2886:001a` succeeds and `xvf3800_init_enabled`), deployment SHALL guarantee that the `radiobox-pipewire` container is the **sole** owner of the XVF3800 sound card by neutralizing the host login-session PipeWire stack. The deployment SHALL mask, for the service user, the units `pipewire.service`, `pipewire-pulse.service`, `wireplumber.service`, `pipewire.socket`, and `pipewire-pulse.socket` — the `.socket` units included, so socket-activation cannot revive the daemon. The neutralization SHALL be idempotent across deploys and SHALL persist across reboot. It SHALL be gated on XVF presence (not on host name), so hosts without the device — including the dev VM — are unaffected.

#### Scenario: Host-session PipeWire is masked after deploy on the Pi

- **WHEN** the deploy completes on a host with the XVF3800 present
- **THEN** for the service user, `systemctl --user is-enabled pipewire.service pipewire-pulse.service wireplumber.service pipewire.socket pipewire-pulse.socket` reports `masked` for every unit
- **AND** no host-session `pipewire`/`wireplumber` process is holding the XVF card

#### Scenario: Only the container PipeWire holds the XVF card

- **WHEN** the stack is up after deploy and the holders of the XVF control device (`/dev/snd/controlC<n>` for the dynamically-resolved "Array" card index) are inspected
- **THEN** the only holder is the `radiobox-pipewire` container's PipeWire/WirePlumber (running as root, the rootful container UID)
- **AND** no process owned by the service-user UID holds the XVF control device or the XVF playback PCM

#### Scenario: Re-running the deploy is a no-op for the masking

- **WHEN** the deploy is run a second time against the same Pi
- **THEN** the masking tasks report no change (the mask symlinks already exist)
- **AND** the host-session PipeWire remains masked

#### Scenario: Hosts without the XVF are unaffected

- **WHEN** the deploy runs against a host with no XVF3800 (e.g. the dev VM)
- **THEN** no host-session PipeWire units are masked on that host
- **AND** the masking tasks short-circuit on the XVF-absent fact

<!--
  DEFERRED: "The audio engine self-heals after an XVF re-enumeration" (the udev
  self-heal, design D4) is NOT part of this change. Resolving its open question
  (whether producers must cascade-restart with the engine) requires a
  destabilizing live-Pi measurement and the live evidence is that producers hang
  after an engine restart. It is split to .scratch/xvf-udev-self-heal-producer-resync/
  and will be added by that follow-up once the producer re-sync is made reliable.
  Masking (above) removes the *contention* cause of re-enumeration wedges; the
  contention-free self-wedge auto-heal is the deferred part.
-->

### Requirement: Deploy verification fails on XVF ownership contention

The verification step SHALL assert single-ownership of the XVF3800 on hosts where it is present: that the host-session PipeWire units are `masked` for the service user, and that no service-user process holds the XVF control device (`/dev/snd/controlC<n>` for the resolved "Array" card index) or its PCM nodes. Verification SHALL fail loudly if either condition is violated, rather than allowing a silent regression to kitchen-audio loss.

#### Scenario: Verification passes when the container is the sole owner

- **WHEN** verification runs on a correctly-provisioned Pi
- **THEN** it confirms the host-session PipeWire units are `masked` and only the container holds the XVF card
- **AND** the verification step reports success

#### Scenario: Verification fails when host contention reappears

- **WHEN** a host-session PipeWire has re-claimed the XVF (e.g. masking was undone) and verification runs
- **THEN** the verification step exits non-zero
- **AND** it identifies the contending service-user process (PID + command) holding the XVF control device
