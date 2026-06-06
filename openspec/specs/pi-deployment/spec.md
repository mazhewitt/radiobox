# pi-deployment Specification

## Purpose

Defines the Raspberry Pi 5 satellite as a supported deployment target for the full Radiobox container stack. The Pi mirrors the UTM VM operationally — same Ansible role chain, same arm64 image build pipeline, same Quadlet templates — with only host-specific configuration differing (USB audio passthrough, audio-tee daemon, Mac-Studio-hosted Ollama as the sole off-Pi runtime dependency).
## Requirements
### Requirement: Pi runs the full Radiobox container stack

The system SHALL deploy the Radiobox container stack on the Pi 5 satellite using the same Ansible roles, Quadlet templates, and arm64 image build pipeline as on the UTM VM. On the Pi, the stack comprises **eight** containers: the seven shared with UTM (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword, whatsapp) plus the Pi-only `radiobox-audio-tee` container that fans out playback to the XVF3800 (AEC reference) and the Apple USB-C dongle (physical playback). On UTM the stack remains the original seven containers — the audio-tee daemon is conditional-out on UTM because UTM has neither an XVF3800 nor the Apple dongle, and a degenerate single-output daemon there would exercise none of the daemon's load-bearing concerns (two-clock drift, AEC alignment). No Pi-specific container images, roles, or Quadlets SHALL exist; the eighth container's deploy SHALL be gated by a single `audio_tee_enabled` host_var (true on the Pi, default false elsewhere).

#### Scenario: All eight containers active on the Pi

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp radiobox-audio-tee` returns `active` for all eight on the Pi

#### Scenario: Seven containers active on the UTM VM (audio-tee conditional-out)

- **WHEN** `make deploy-utm` completes successfully on a host with `audio_tee_enabled: false`
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp` returns `active` for all seven on UTM
- **AND** `systemctl status radiobox-audio-tee.service` reports the unit as `not-found` or `inactive (disabled)` (no audio-tee container on UTM)

#### Scenario: Pi reuses unchanged Ansible roles

- **WHEN** the bootstrap playbook runs against the `pi` host group
- **THEN** the role chain executed is identical to the UTM target (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- **AND** no role contains a `when: inventory_hostname == 'radiobox-pi'` style branch
- **AND** the audio-tee container is added to the deploy via the same `quadlet_install` role and `image_delivery` source-rev path mapping as the seven shared containers, gated only by `audio_tee_enabled`

### Requirement: USB audio device is passed through to the wakeword, piper, and audio-tee containers

The system SHALL detect `/dev/snd` on the Pi at deploy time and configure the wakeword, piper, **and audio-tee** Quadlets to expose it via `AddDevice=/dev/snd` and `GroupAdd=audio`. This SHALL use the existing `image_delivery` role's auto-detection mechanism without additional Pi-specific logic. The wakeword container SHALL be able to open the operator-supplied capture device on startup, the piper container SHALL be able to play synthesised speech through `plug_tee`, and the audio-tee daemon container SHALL be able to open `hw:Loopback,1,0` (capture from the kernel loopback) and the two physical playback devices (`hw:CARD=Dongle`, `hw:CARD=Array`). None of these containers SHALL require host-side ALSA configuration beyond `/etc/asound.conf` and `/etc/modules-load.d/snd-aloop.conf` to function.

#### Scenario: USB mic visible inside wakeword container

- **WHEN** a USB microphone is plugged into the Pi and the deploy has run
- **THEN** `podman exec radiobox-wakeword arecord -l` lists the USB capture device
- **AND** `podman inspect radiobox-wakeword` shows the `audio` GID in the container's supplementary groups

#### Scenario: Wakeword container opens the configured capture device on startup

- **WHEN** `radiobox-wakeword.service` starts on the Pi with `RADIOBOX_WAKE_CAPTURE_DEVICE` set to the inventory-supplied value
- **THEN** the service reaches its main loop without raising "No input device matching" or equivalent PortAudio enumeration errors
- **AND** `journalctl -u radiobox-wakeword.service` shows openwakeword reporting an open capture stream
- **AND** the service stays active for at least 60 seconds without restart

#### Scenario: Piper container plays synthesised speech through plug_tee

- **WHEN** the orchestrator (or a manual `curl`) issues `POST /speak` to `radiobox-piper` with `RADIOBOX_TTS_AUDIO_OUT=alsa` and `RADIOBOX_TTS_AUDIO_DEVICE=plug_tee`
- **THEN** the request returns 2xx
- **AND** `journalctl -u radiobox-piper.service` does not contain `pcm_dmix.c: unable to open slave` or equivalent ALSA configuration errors
- **AND** audio is audible on the A10 (operator-verified)

#### Scenario: audio-tee daemon opens loopback capture and both physical outputs

- **WHEN** `radiobox-audio-tee.service` starts on the Pi
- **THEN** the service reaches its main loop within 5 seconds without raising ALSA "device or resource busy" or "no such device" errors
- **AND** `podman exec radiobox-audio-tee arecord -l` lists `hw:Loopback,1,0`
- **AND** `podman exec radiobox-audio-tee aplay -L | grep -E "hw:CARD=(Dongle|Array)"` lists both physical playback devices
- **AND** the daemon's first structured journald snapshot within 10 seconds shows non-zero `period_us_dongle` and `period_us_xvf`

#### Scenario: No audio device passthrough on hosts without /dev/snd

- **WHEN** the same playbook runs on a host with no sound hardware (e.g., a CI fixture VM)
- **THEN** the rendered Quadlet contains the `# AddDevice omitted` comment, not an `AddDevice=` line
- **AND** the wakeword container starts but logs a clear warning about absent capture hardware
- **AND** the audio-tee container is not deployed (gated off by `audio_tee_enabled: false` on hosts without the requisite hardware)

### Requirement: snd-aloop kernel module loaded at boot on the Pi

The Pi SHALL have the `snd-aloop` kernel module loaded automatically at boot via `/etc/modules-load.d/snd-aloop.conf` (deployed by the Ansible base role). The module SHALL be loaded with `options snd-aloop index=10` to pin the loopback card's index to a known position regardless of USB device enumeration order. The `radiobox-audio-tee.service` SHALL be ordered (via systemd `After=`) such that it does not attempt to start until the module is loaded.

#### Scenario: snd-aloop loaded after boot

- **WHEN** the Pi has booted and reached `multi-user.target`
- **THEN** `lsmod | grep -E '^snd_aloop'` lists `snd_aloop` as loaded
- **AND** `cat /proc/asound/cards | grep -E '^ ?10 \[Loopback'` returns a match (card at index 10 named `Loopback`)

#### Scenario: Module config persists across reboot

- **WHEN** the Pi is rebooted
- **THEN** `/etc/modules-load.d/snd-aloop.conf` is present with content including `snd-aloop`
- **AND** within 30 seconds of boot reaching `multi-user.target`, `lsmod | grep snd_aloop` returns a match

#### Scenario: audio-tee waits for the module

- **WHEN** the audio-tee service unit is examined
- **THEN** the unit file contains a directive ensuring the snd-aloop module is loaded before service start (e.g. `After=systemd-modules-load.service`, or an explicit `ExecStartPre=/sbin/modprobe -q snd-aloop`)
- **AND** the service does not start before the module has been successfully loaded

### Requirement: Apple USB-C audio dongle is a required hardware peripheral on the Pi

The Pi 5 satellite SHALL operate with the Apple USB-C → 3.5 mm Headphone Jack Adapter (USB VID:PID `05ac:110a`) attached as a physical peripheral, driving the A10 MkII W speaker via the dongle's 3.5 mm output. The XVF3800's own 3.5 mm output SHALL be physically disconnected from the A10's Aux In and SHALL be left floating (the chip's on-chip DAC continues to drive its now-disconnected jack into open air, which is harmless and required to keep `AEC_FAR_EXTGAIN` non-zero per XMOS UG §4.2.6). The deploy verification step SHALL confirm the dongle is enumerated and the udev rule has assigned it the short-id `Dongle`.

#### Scenario: Dongle enumerated with the stable card id at deploy time

- **WHEN** `make verify-pi` runs after a successful `make deploy-pi`
- **THEN** the verify step confirms `cat /proc/asound/cards` contains a card with short-id `Dongle` for USB vendor:product `05ac:110a`
- **AND** the verify step exits 0

#### Scenario: Missing dongle fails verify-pi

- **WHEN** `make verify-pi` runs and the dongle is not enumerated (operator forgot to plug it in, or the powered hub providing PD power is off)
- **THEN** the verify step exits non-zero with a clear error message naming the missing dongle and pointing at the udev rule and the powered-hub power dependency

#### Scenario: XVF3800 jack disconnection check is documented in the deploy README

- **WHEN** an operator reads `deploy/ansible/roles/quadlet_install/README.md`
- **THEN** the file documents that the XVF3800's 3.5 mm jack must be physically disconnected from the A10's Aux In as part of cutover
- **AND** documents that the chip's DAC continues running into open air by design
- **AND** documents the rollback procedure to reconnect the jack if reverting to single-path operation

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

The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`. `make verify-pi` SHALL exit non-zero if the Pi-specific audio loop, idempotency, or post-reboot health checks fail.

#### Scenario: deploy-pi is idempotent

- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo

- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password

#### Scenario: verify-pi covers the audio loop end-to-end

- **WHEN** `make verify-pi` runs against a Pi with USB audio attached
- **THEN** the playbook asserts `arecord -l` inside the wakeword container lists the USB device
- **AND** asserts the `audio` GID is present in `podman inspect radiobox-wakeword`
- **AND** issues a `POST /speak` to piper and asserts a 2xx response with no ALSA slave errors in the journal
- **AND** exercises a wake-detection fixture (or scripted intent) and asserts the orchestrator records a span entry through to `voice.intent`
- **AND** the playbook exits 0 only if all four assertions pass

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

### Requirement: Pi exposes a dedicated audio sink for the timer chime

The system SHALL configure a dedicated ALSA sink (or equivalent PortAudio device alias) for the timer chime, separate from the canned-ack sink, the Piper TTS sink, and the resolver mpv sink. Per the Pi audio architecture (`project_pi_audio_three_sinks` memory), each playback path needs its own override or it silently falls back to HDMI.

The chime sink SHALL be defined in the Pi's `asound.conf` (baked into the satellite image or rendered by the deploy) and SHALL be addressable by name. The wakeword/satellite container SHALL receive the chime-sink name via env var (e.g. `RADIOBOX_CHIME_DEVICE`) and SHALL use it whenever it plays a chime WAV.

The chime sink SHALL share the same hardware output as the other playback sinks (USB DAC or analogue jack) — they SHALL all mix via dmix to the same physical output. Per `project_alsa_dmix_ipc_namespace`, all containers using shared dmix SHALL run with `--ipc=host` so SysV SHM is shared across containers.

#### Scenario: Chime device env var is rendered into the satellite container

- **WHEN** `make deploy-pi` completes
- **THEN** `/etc/radiobox/wakeword.env` (or equivalent satellite env file) on the Pi contains `RADIOBOX_CHIME_DEVICE=<name>`
- **AND** the value matches an alias defined in the rendered `asound.conf`

#### Scenario: Chime plays through the USB DAC, not HDMI fallback

- **WHEN** the orchestrator triggers a chime via the satellite
- **AND** a USB DAC is the configured audio output
- **THEN** the chime is audible through the USB DAC speakers
- **AND** the chime is NOT audible on the HDMI output
- **AND** `journalctl -u radiobox-wakeword.service` does not contain device-fallback warnings

#### Scenario: Chime sink missing at deploy fails the deploy

- **WHEN** `make deploy-pi` runs against a host whose inventory does not define the chime sink alias
- **THEN** the playbook fails with a clear error during the audio-config phase
- **AND** no satellite restart is attempted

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

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged working tree
- **THEN** the second run's PLAY RECAP shows `changed=0` for the `image_delivery` role
- **AND** no `prune <service> tarballs` handler fires on the second run
- **AND** `/var/cache/radiobox/images/` is byte-identical between the two runs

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
- **AND** no other role behaviour changes

#### Scenario: Retention is host-agnostic

- **WHEN** the `image_delivery` role runs against the UTM target with the same `radiobox_image_cache_keep` value
- **THEN** `/var/cache/radiobox/images/` on the UTM is bounded to the same number of tarballs per service as on the Pi
- **AND** the role contains no `when: inventory_hostname == 'radiobox-pi'` style branching for the retention step

### Requirement: Image tags are per-service and content-stable

The system SHALL compute a separate revision identifier per service image, derived from the git history of that service's build inputs. A deploy whose source change touches only one service SHALL rebuild and re-transfer only that service's image; the other services' tarballs SHALL remain valid and SHALL be skipped at both the control-machine `creates:` guard and the target-side `copy:` checksum.

Per-service revs SHALL be computed via `git log -1 --format=%h -- <paths...>` (the last commit that touched the service's declared paths) for clean trees, and `<last-commit>-dirty-<epoch>` for trees with uncommitted changes under those paths. Other services SHALL NOT inherit the dirty suffix from an unrelated service's dirty files.

The deploy-time epoch SHALL be evaluated via `lookup('pipe', 'date +%s')` and not via `ansible_date_time.epoch`. The cached fact value violates the invariant that "the same dirty source twice produces two different tags" and is therefore not a usable source for the dirty suffix.

The path map (which files belong to which service's build inputs) SHALL live in `deploy/ansible/roles/image_delivery/vars/main.yml` and SHALL fully cover each service's `podman build` context (Containerfile + source + build-arg-referenced files). Path-map drift SHALL be the only failure mode by which an unchanged-looking image silently masks a real source change; the `verify` role SHALL include an explicit assertion that the locally-tagged image's rev matches `git log -1 -- <paths>` for that service at the current HEAD.

The image-tag layout SHALL remain `<service-prefix>-<rev>` (e.g. `debian-trixie-a1b2c3d`, `v1.0.0-a1b2c3d`). Only the *value* of the rev placeholder changes; tarball filenames under `.cache/radiobox/images/` and `/var/cache/radiobox/images/` retain the same shape. The gluetun special case (`ghcr.io/qdm12/gluetun:vX.Y.Z`) is preserved unchanged.

For services that combine an operator-controlled upstream pin with local patches (today: `whatsapp`), the resolved image tag SHALL include BOTH the upstream pin AND a local-tree component derived from `git log -1 --format=%h -- <service-paths>`, so that a committed change touching the service's paths always changes the tag. The dirty suffix continues to participate as a third segment for uncommitted iteration. Concretely for `whatsapp` the tag layout is `v0.2.0-<bridge-sha-short>-<local-rev>[-dirty-<epoch>]`, where the upstream pin (`whatsapp_bridge_commit_sha`) SHALL be stored in `deploy/whatsapp/upstream.yml` (loaded by the role) so that bumping the pin is itself a commit touching `deploy/whatsapp/**` and therefore advances the `<local-rev>` segment. The previous tag shape `v0.2.0-<bridge-sha-short>[-dirty-<epoch>]` (upstream pin plus dirty suffix only) SHALL NOT be reachable, because under it a committed local patch resolves to the same tag as the pre-patch build and silently reuses the cached tarball.

The `image_delivery` role SHALL emit an end-of-deploy summary listing each service's resolved tag and whether the tarball was transferred this run (`built`) or already-present on the target (`reused`). The summary runs on the success path; partial-failure diagnostics remain the responsibility of PLAY RECAP and the failed-task output.

#### Scenario: A single-service commit rebuilds only that service

- **GIVEN** the working tree is clean and the previous deploy is on the Pi at SHAs `chromium=A, resolver=A, orchestrator=A, piper=A, wakeword=A, whatsapp=A`
- **WHEN** the next commit modifies only `crates/radiobox-orchestrator/src/main.rs` (giving HEAD a new short SHA `B`)
- **AND** `make deploy-pi` runs
- **THEN** the end-of-deploy summary shows `orchestrator tag=debian-bookworm-B action=built` and the other five services as `action=reused`
- **AND** the Ansible `Copy <service> image archive to target` task is `changed=true` only for orchestrator
- **AND** the PLAY RECAP for the `image_delivery` role shows fewer `changed=` than under the previous monorepo-wide rev scheme

#### Scenario: An idempotent deploy reuses every tarball

- **WHEN** `make deploy-pi` runs twice in succession against an unchanged working tree
- **THEN** the second run shows all six services as `action=reused` in the summary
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
- **THEN** the activations record's `route_path` is `picker`, not `aggregator`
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

