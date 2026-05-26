# quadlet_install role

Deploys systemd-managed Podman containers via Quadlet unit files for Radiobox orchestrator, resolver, satellite services, and audio-tee daemon.

## Audio-tee daemon — architecture and cabling

The audio-tee daemon (`radiobox-audio-tee.service`) bridges concurrent audio writers to two USB audio devices at different rates via a single ALSA sink (`plug_tee`). Enabled on the Pi only; disabled on UTM (see design.md § "Open Questions" question 6).

### Hardware wiring (production)

1. **XVF3800 3.5 mm jack: DISCONNECTED from A10**  
   The chip still receives audio over USB (AEC reference) but no longer acoustically drives the A10. Leave the jack in place (open-circuit is fine); the DAC stays active to maintain `AEC_FAR_EXTGAIN` non-zero.

2. **Apple USB-C → 3.5 mm dongle (A2049): CONNECTED to A10 Aux In (set to Low)**  
   Provides audible playback at 48 kHz. The A10's Aux In buffer is set to **Low** (≈70 ms) instead of High (≈800 ms) to minimize round-trip latency.

3. **Powered USB-C hub: supplies 5V PD to the Pi 5**  
   The dongle plugs into a powered USB-C hub (e.g., Anker 3-port USB-A + 1× USB-C) that also provides Power Delivery to the Pi. Ensures the Pi doesn't exceed its USB power budget when both XVF3800 and dongle enumerate simultaneously.

### udev stable card naming

Deployed to `/etc/udev/rules.d/85-radiobox-dongle.rules`:

```
# Apple USB-C to 3.5mm Headphone Jack Adapter (A2049)
ACTION=="add", SUBSYSTEM=="sound", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="110a", ATTR{id}="Dongle"
```

Pins the Apple dongle to a stable ALSA card ID (`hw:CARD=Dongle`) regardless of USB enumeration order. Verified via `cat /proc/asound/cards` after each deploy/reboot.

### snd-aloop kernel module

The daemon reads from `hw:Loopback,1,0` (reader endpoint) while ALSA dmix writers attach to `hw:Loopback,0,0` (writer endpoint).

**Loaded via `/etc/modules-load.d/snd-aloop.conf`:**

```
snd-aloop
options snd-aloop index=10
```

**Rationale for `index=10`:** Pins the loopback module to a fixed card index so asound.conf can reliably reference `hw:Loopback,0,0` and `hw:Loopback,1,0` without interference from hot-plugged USB devices shifting card indices.

### IPC namespace: ALL `plug_tee` writers MUST use `--ipc=host`

**Critical:** dmix uses SysV shared memory keyed by `ipc_key` to coordinate concurrent writers. A container with a private IPC namespace cannot attach to the host dmix instance and will silently create its own dmix, causing two independent dmix processes to contend on `hw:Loopback,0,0`.

**Audit checklist (design.md D8):**  
All Quadlet templates under `deploy/ansible/roles/quadlet_install/templates/` that write to `plug_tee` must declare `IPCNamespace=host`:

- ✓ `radiobox-audio-tee.container.j2` — daemon itself
- ✓ `radiobox-satellite.container.j2` — wakeword + canned-ack
- ✓ `radiobox-piper.container.j2` — TTS output
- ✓ `radiobox-resolver.container.j2` — mpv playback
- ✓ `radiobox-librespot.container.j2` — Spotify playback
- ✓ `radiobox-orchestrator.container.j2` — voice timers chime

**Verification:**  
`make verify-pi` asserts `podman inspect <container> | jq -r '.HostConfig.IpcMode' == "host"` for each container above.

## Rollback procedure (design.md D10)

If the audio-tee daemon is unstable or causes a regression, rollback takes ~5 minutes:

1. **Stop the daemon:**
   ```bash
   systemctl stop radiobox-audio-tee.service
   ```

2. **Revert 5 knobs in `host_vars/radiobox-pi.yml`:**
   ```yaml
   wake_ack_device: "plug_XVF3800"           # was plug_tee
   piper_output_device: "plug_XVF3800"       # was plug_tee
   wake_chime_device: "plug_XVF3800_chime"   # was plug_tee
   resolver_playback_device: "plug_XVF3800"  # was plug_tee
   librespot_alsa_device: "plug_XVF3800"     # was plug_tee
   ```

3. **Revert volume control (if Option A was deployed):**
   ```yaml
   resolver_alsa_device: "hw:CARD=Array"        # was hw:CARD=Dongle
   resolver_alsa_mixer_control: "PCM"            # was Headphone
   xvf3800_init_pcm_baseline: 100                # was 100 (no change)
   ```

4. **Redeploy (no image rebuild needed):**
   ```bash
   make deploy-pi
   ```

5. **Hardware reconnection (manual, ~1 min):**
   - Disconnect Apple dongle from USB-C hub.
   - Reconnect XVF3800 3.5 mm jack to A10 Aux In.

Services resume with audio routed back through `plug_XVF3800`.

## Systemd ordering constraints

The daemon must consume the loopback capture side before any writer tries to open `plug_tee`, otherwise dmix will attach to an empty loopback buffer and xrun immediately.

**Unit dependencies (set in Quadlet `[Unit]` sections):**

```
sound.target
  └── radiobox-audio-tee.service          [After=sound.target systemd-modules-load.service]
        ├── radiobox-satellite.service    [After=radiobox-audio-tee.service]
        ├── radiobox-piper.service        [After=radiobox-audio-tee.service]
        ├── radiobox-resolver.service     [After=radiobox-audio-tee.service]
        ├── radiobox-librespot.service    [After=radiobox-audio-tee.service]
        └── radiobox-orchestrator.service [After=radiobox-audio-tee.service]
```

## Environment and diagnostics

### Check daemon is running

```bash
systemctl is-active radiobox-audio-tee.service
systemctl status radiobox-audio-tee.service
```

### Monitor structured logs

```bash
# Real-time control window events (queue depth, ratio, xruns):
journalctl -u radiobox-audio-tee.service -f --output=json \
  | jq 'select(.event=="control_window") | {timestamp, queue_depth_dongle, queue_depth_xvf, xrun_count_dongle, xrun_count_xvf}'

# Error-level events (xruns, reopens, cap saturation):
journalctl -u radiobox-audio-tee.service -f --output=json --priority=err
```

### Verify device enumeration

```bash
# Confirm dongle has stable card ID:
cat /proc/asound/cards | grep Dongle

# Confirm loopback is at index 10:
cat /proc/asound/cards | grep Loopback

# Confirm XVF3800 is available (Array short-id):
arecord -l | grep Array
```

### Check health via `make verify-pi`

```bash
make verify-pi
# Includes:
# - systemctl is-active radiobox-audio-tee.service
# - structured log line emitted in the last 60 seconds
# - no xrun events in the last 5 minutes
# - queue-depth p95 within ±2 periods of target
```
