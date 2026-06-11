## RENAMED Requirements

- FROM: `### Requirement: USB audio device is passed through to the wakeword, piper, and audio-tee containers`
- TO: `### Requirement: USB audio device is passed through to the PipeWire container`

## MODIFIED Requirements

### Requirement: Pi runs the full Radiobox container stack

The system SHALL deploy the Radiobox container stack on the Pi 5 satellite using the same Ansible roles, Quadlet templates, and arm64 image build pipeline as on the UTM VM. On the Pi, the stack comprises the seven containers shared with UTM (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword, whatsapp) plus, gated by `pipewire_enabled`: the `radiobox-pipewire` container (PipeWire + WirePlumber, owns the XVF3800 card, exposes the `kitchen` XVF-DAC sink and a `living_room` pipe-sink), and the `radiobox-airplay` sidecar (a `pyatv` AirPlay-2 sender that reads the pipe-sink FIFO and streams to the Onkyo, plus eISCP wake). The former `radiobox-audio-tee` container is removed (see capability `audio-tee`). The `kitchen` zone is **Pi-only** — it needs the physical XVF3800 DAC, which UTM lacks. The `living_room` AirPlay path needs only same-subnet mDNS to the Onkyo, and the UTM VM is bridged onto the Onkyo's `192.168.2.x` subnet, so the live AirPlay path IS validatable on UTM (live FIFO → Onkyo confirmed audible from UTM, 2026-06-09) — UTM is not restricted to mocked zone logic. By default UTM deploys with `pipewire_enabled: false` (the zone feature is opt-in), but it can be enabled on UTM to exercise the real living-room path. No Pi-specific container images, roles, or Quadlets SHALL exist; the PipeWire + airplay containers' deploy SHALL be gated by the single `pipewire_enabled` host_var (true on the Pi, default false elsewhere).

#### Scenario: PipeWire container active on the Pi

- **WHEN** `make deploy-pi` completes successfully with `pipewire_enabled: true`
- **THEN** `systemctl is-active radiobox-pipewire` returns `active` on the Pi
- **AND** the PipeWire graph exposes both the `kitchen` and `living_room` sinks

#### Scenario: Audio-tee container is gone

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl status radiobox-audio-tee.service` reports the unit as `not-found` (the container and its Quadlet are removed)
- **AND** no `snd-aloop` module is loaded for audio routing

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
- **THEN** the role chain executed is identical to the UTM target (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- **AND** no role contains a `when: inventory_hostname == 'radiobox-pi'` style branch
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

## ADDED Requirements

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

## REMOVED Requirements

### Requirement: snd-aloop kernel module loaded at boot on the Pi

**Reason:** The `snd-aloop` loopback existed solely for the audio-tee daemon's reader/writer split. With PipeWire as the mixer and the tee removed, no loopback is needed.
**Migration:** Remove `/etc/modules-load.d/snd-aloop.conf` and the `dmix_aloop`/`plug_tee` entries from `asound.conf`; audio mixing is done by PipeWire.

### Requirement: Apple USB-C audio dongle is a required hardware peripheral on the Pi

**Reason:** The dongle was the tee's physical playback output; it is already unused in `direct-48k` and is fully removed by the PipeWire migration (the XVF onboard DAC is the kitchen output).
**Migration:** Remove the `85-radiobox-dongle.rules` udev rule and all `hw:CARD=Dongle` references; the dongle is no longer required hardware.
