## Context

`pi-podman-deployment` (archived 2026-05-07) successfully shipped the six-container stack to the Pi 5 with `failed=0` and validated UK egress + BBC HLS + cross-subnet Ollama. What didn't work end-to-end was the local audio loop:

- **Wakeword**: `radiobox-wakeword` crashlooped with `ValueError: No input device matching 'plughw:CARD=C50,DEV=0'`. The Quadlet correctly mounts `/dev/snd` and adds the `audio` GID, but PortAudio's enumeration inside the container (Debian-slim base with `libportaudio2`/`alsa-utils`) only lists raw `hw:` PCMs — `Chat 50: USB Audio (hw:2,0)`. The plug layer that gives `plughw:` its rate-conversion magic is delivered by `/usr/share/alsa/alsa.conf` + a global `/etc/asound.conf` populated on the host, neither of which exists in the container image.
- **Piper**: `/speak` fails inside `radiobox-piper` with `ALSA lib pcm_dmix.c: unable to open slave`. Same root cause — `aplay` defaults to `default` → `dmix` → a non-existent slave because there's no in-container ALSA config naming a real PCM.

Plus, six verification scenarios from the prior change were marked `[~]` deferred:
- `4.3` arecord -l shows USB device inside wakeword container.
- `4.4` audio GID present in `podman inspect`.
- `5.1`–`5.3` end-to-end wake → intent → piper output on the Pi.
- `6.1` idempotency rerun (`changed=0`).
- `6.2` post-reboot health.

`6.1` has a known pre-existing blocker: the `gluetun_netns` role unconditionally `changed_when: true` on the "Tag Gluetun image as local" task ([deploy/ansible/roles/gluetun_netns/tasks/main.yml:34](deploy/ansible/roles/gluetun_netns/tasks/main.yml#L34) and [:47](deploy/ansible/roles/gluetun_netns/tasks/main.yml#L47)). That forces `changed=1` on every run on UTM too — fixing it here is a side benefit.

## Goals / Non-Goals

**Goals:**
- Wakeword container opens the Pi's USB capture device on startup with the inventory-supplied `wake_capture_device` and successfully runs the openwakeword loop.
- Piper container plays TTS audio out the Pi's USB output device when the orchestrator hits `/speak`.
- Idempotent rerun: `make deploy-pi` twice in succession reports `changed=0`.
- All deferred scenarios from `pi-podman-deployment` (4.3, 4.4, 5.1–5.3, 6.1, 6.2) pass and are recorded.
- The fix is generic — same image works on UTM and on Pi without per-host conditionals (matches the "Pi mirrors UTM" rule from the prior change).

**Non-Goals:**
- ReSpeaker XVF3800 hardware migration — separate change when the device arrives.
- Switching wake word engine, TTS engine, or audio backend (ALSA stays).
- Container image rebase (Debian-slim for wakeword, Ubuntu 22.04 for piper stay).
- Changes to the orchestrator, resolver, gluetun, or chromium containers' audio behavior.
- Rewriting the `_audio_device_directive` auto-detection — it works correctly; the gap is *inside* the container, not in the Quadlet directives.

## Decisions

### Decision 1: Bake a default `/etc/asound.conf` into the wakeword and piper images

The simplest fix is an image-level one: ship a permissive `/etc/asound.conf` that defines `default` and `pcm.hw_C50` aliases pointing at `hw:0,0` (USB cards typically register as card 0 on the Pi when onboard audio is disabled, or card 2 when not — see Decision 2). The config is small, deterministic, and survives rebuilds.

**Alternatives considered:**

- **Mount a host-rendered `/etc/asound.conf` via Quadlet `Volume=`**: Keeps images unchanged but couples deployment-time config to a runtime mount. Adds a new file the operator can break. Rejected — image-level is simpler.
- **Set `ALSA_CONFIG_PATH` in the env file pointing to a baked-in alternate config**: Equivalent to baking it as `/etc/asound.conf`, more indirect. Rejected.
- **Switch wakeword from PortAudio to direct ALSA via `arecord` subprocess**: Big code change in `satellite/`, not worth it.

### Decision 2: Wakeword uses a baked-in PortAudio-compatible alias (`plug_C50`); piper uses standard ALSA syntax (`hw:CARD=C50,DEV=0`)

PortAudio (the engine behind `sounddevice`) does **not** parse ALSA `hw:CARD=<name>,DEV=<n>` syntax — it enumerates devices by name from `/etc/asound.conf` and does substring matching against the enumerated names. Inside our wakeword image, `python -c 'import sounddevice as sd; print(sd.query_devices())'` lists three devices: the positional `Chat 50: USB Audio (hw:2,0)`, plus the `hw_C50` and `plug_C50` aliases we bake into `satellite/etc/asound.conf`. Passing `hw:CARD=C50,DEV=0` to `sd.InputStream(device=...)` raises `ValueError: No input device matching ...`.

The wakeword container therefore uses `wake_capture_device: "plug_C50"` — a baked-in alias name that PortAudio enumerates, with a `type plug` wrapper providing automatic sample-rate conversion if the device doesn't natively match openwakeword's 16kHz mono.

`aplay` (used by the piper wrapper) parses standard ALSA syntax correctly, so piper continues to use `piper_output_device: "hw:CARD=C50,DEV=0"` — symbolic (survives card-index reshuffle), no plug overhead.

**History — this decision was corrected during implementation.** The original plan was to use `hw:CARD=C50,DEV=0` for both wakeword and piper. The wakeword container then crashlooped 235 times with `ValueError: No input device matching 'hw:CARD=C50,DEV=0'`, even though `arecord -L` inside the container listed the device cleanly. The asound.conf bake was correct; the override value was wrong for PortAudio specifically.

**Alternatives considered:**

- **Use the `hw_C50` alias (no plug)**: also enumerated by PortAudio, no plug overhead, but Chat 50 must natively support 16kHz mono. `plug_C50` is safer with negligible CPU cost on the Pi 5.
- **Use the substring `"Chat 50"`**: PortAudio matches on substring, so this would also resolve to device 0. Less explicit than `plug_C50`; risk of clashing with a future second device whose name contains "Chat 50".
- **Stick with `plughw:` and fix the alsa config so the plug layer is loaded**: Requires `/usr/share/alsa/alsa.conf` to be present and PortAudio's lib to find it. We'd still need to ship `/etc/asound.conf` anyway.

### Decision 3: Fix `gluetun_netns` idempotency by replacing `changed_when: true` with a tag-existence check

The two `podman tag` tasks should be `changed_when: false` (always-safe, no-op when tag exists) — or, more cleanly, gated on a check that runs `podman image exists "{{ gluetun_local_image }}"`. The simpler `changed_when: false` is fine: `podman tag` is idempotent at the daemon level (re-tagging the same image is a no-op).

**Alternatives considered:**

- Use `containers.podman.podman_tag` module instead of raw `command:` — module reports actual change state. Cleaner but a bigger diff and adds a module dep we may not already have. Rejected for this change; can be a future refactor.

### Decision 4: Run the deferred verification scenarios as an Ansible play under `verify-pi`

Rather than a one-off shell script, extend the existing `verification` role (already invoked by `make verify-pi` via `verify.yml`) with Pi-specific assertion tasks gated on `inventory_hostname in groups['pi']` — so `make verify-pi` becomes a self-contained CI gate. Each deferred scenario maps to an Ansible task with a clear `assert:` or `command:` failure mode.

The reboot test (6.2) is performed manually once and recorded in the change's tasks.md — automating reboot is over-engineering for a single-host satellite.

## Risks / Trade-offs

- **[Risk] Card index isn't always 0 on the Pi** → Mitigation: the inventory-supplied `wake_capture_device` is the single source of truth; we use `hw:CARD=C50` (symbolic) not `hw:0,0` (positional). The baked `/etc/asound.conf` defines `default` as `hw:CARD=C50` only as a fallback — operator override always wins.
- **[Risk] piper's HTTP wrapper currently spawns `aplay` (or similar) with a hardcoded device** → Mitigation: confirm via reading [tts/](tts/) source — if hardcoded, expose via env var (`RADIOBOX_TTS_OUTPUT_DEVICE` similar to `RADIOBOX_WAKE_CAPTURE_DEVICE`). Add to `piper.env.j2` and `host_vars/radiobox-pi.yml`.
- **[Risk] ALSA dmix in containers gives concurrent-playback silence not errors** → Mitigation: scenario 5.3 explicitly sequences a single `/speak` call after wake, doesn't rely on overlap.
- **[Risk] Gluetun tag fix passes locally but masks a real "needs re-tag after image pull" case** → Mitigation: the upstream `containers.podman.podman_image` task already handles the pull; tagging is purely a rename for local consumption. Re-tagging an existing image is genuinely idempotent.
- **[Trade-off] Image rebuild required on both wakeword and piper** → Both images already rebuild on every commit (tags include git SHA), so this is not a new operator step — but image cache will be invalidated for the next deploy.

## Migration Plan

1. Land the image and Ansible changes on a feature branch.
2. `make deploy-pi` to ship rebuilt images and updated config.
3. Run new `make verify-pi` — must pass all 6 deferred scenarios.
4. Manual reboot test: `ssh radiobox-pi sudo reboot`, wait 60s, run `make verify-pi` again.
5. Smoke `make verify-utm` to confirm no UTM regression (especially gluetun idempotency on UTM).
6. Merge.

Rollback: each commit is independently revertable; the gluetun fix can be reverted without affecting audio fixes and vice versa.

## Open Questions

- Does piper's HTTP wrapper expose an output-device env var today, or do we need to add one? (Resolve in task 1 by reading [tts/](tts/) source.)
- Should the Pi's `radiobox_audio_out` var stay `"alsa"` or gain a richer device hint? Default `_radiobox_audio_out` resolution in `env_rendering` already handles `null`/`alsa` based on `/dev/snd` existence — leave that auto-detection alone, add device selection on top.
