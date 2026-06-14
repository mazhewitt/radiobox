# VMware Fusion VM Requirements (Slice 9.5)

Everything needed to provision the laptop-hosted Fusion VM that validates the
slice-9 wake-word architecture end-to-end with **real mic + speaker** before
Pi hardware lands. The Lima `vz` guest remains the CI driver
([deploy/vm/VM-REQUIREMENTS.md](../vm/VM-REQUIREMENTS.md)); Fusion is the
hands-on integration driver.

## Why Fusion for the dev VM

Fusion provides stable networking and audio passthrough. macOS 26's UTM with
bridged networking encounters a known QEMU freeze bug that prevents guest
resumption. Fusion's NAT networking (vmnet8) avoids this while providing
reliable LAN access to the Ollama inference host.

Fusion exposes a "Sound" device in per-VM settings that bridges the macOS mic
**and** speaker straight into the guest as a single HDA codec. This is the
laptop-native path that enables live microphone input (`arecord`) inside the guest.

## Base system

- **VMware Fusion** ≥ 13.x on macOS (Apple Silicon)
- **Debian 13 / trixie** (arm64) — same base image family as the Lima qemu
  guest used in slice 8
- **CPU:** 4 cores
- **RAM:** 4 GiB
- **Disk:** 60 GiB (room for six container images plus voice-pipeline
  fixtures)
- **Network:** NAT (Fusion vmnet8) — the VM reaches the Ollama inference host
  via the vmnet8 NAT subnet (192.168.158.0/24) at static lease `radiobox-vm`
  (192.168.158.129).

## Fusion VM settings

These are the non-default settings that matter:

| Setting | Value | Why |
|---|---|---|
| Processors | 4 | Sufficient for container workloads |
| Memory | 4 GB | Sufficient for six Quadlet containers + Chromium |
| Hard Disk | 60 GB | Room for six image archives + fixtures |
| **Sound Card** | **Enabled, default device** | Bidirectional mic + speaker passthrough — this is the whole point |
| Network Adapter | NAT (`vmnet8`) | Outbound LAN access to Ollama; no inbound exposure needed |
| NIC Type | E1000e (default) | Standard Intel 1000 Mbps |
| Display | Console only | SSH only; no GUI required |

The Sound Card is the load-bearing toggle. Without it the guest sees no
ALSA capture card and `arecord -l` reports `no soundcards found`.

## macOS prerequisites

- **Microphone TCC permission for Fusion.** On first capture macOS will prompt
  for mic access; granted once, persists. If denied the guest sees the
  capture card but `arecord` returns silence with no error — confirm with
  System Settings → Privacy & Security → Microphone if a fixture-mode
  fallback unexpectedly outperforms live mode.
- **Speaker output** routes to whichever output device macOS is currently
  using; no extra permission required.
- **Fusion networking:** the VM is accessed via the hostname alias `radiobox-vm`
  which resolves to 192.168.158.129 on the vmnet8 NAT subnet. An `/etc/hosts`
  entry on the Mac ensures DNS works when mDNS does not cross the NAT boundary.

## Guest packages

The slice-9 satellite stack runs in containers, but the host needs ALSA
userspace for diagnostics and for the `audio` group to exist:

```bash
sudo apt-get update
sudo apt-get install -y alsa-utils
```

Confirm the codec is present from inside the guest before running deploy:

```bash
arecord -l    # expect at least one capture device, e.g. card 0: ICH ...
aplay   -l    # expect the same card for playback
```

If `arecord -l` shows no cards, stop and fix Fusion Sound settings — the rest
of the slice will not work.

## Guest user `audio` group membership

`/dev/snd/*` is owned `root:audio`. The container user inside the wakeword
and Piper images must be in the `audio` group, and so must the SSH login
user used to drive `arecord`/`aplay` for diagnostics. The Ansible-rendered
Quadlets add the container user automatically; for the SSH user:

```bash
sudo usermod -aG audio "$USER"
# log out and back in for the group to take effect
```

Without this, non-root `aplay` and `arecord` fail with
`cannot find card '0'` even though the kernel sees the device — same
failure mode that bit Lima qemu in slice 8.

## Networking and reach

- The guest must reach the Ollama inference host on the LAN
  (`http://host.local:11434` or `http://<inference-host-ip>:11434`).
- The guest is accessed from the laptop via the hostname alias `radiobox-vm`
  (192.168.158.129) on Fusion's vmnet8 NAT subnet. The `/etc/hosts` entry on
  the Mac ensures this name resolves even though mDNS does not cross NAT.
- NordVPN runs **inside the Gluetun container** in the `bbc` netns, not on
  the guest itself. No host-level VPN client install required.

## Deploy entry point

Slice 9.5 uses the same Ansible control plane as the Lima path. The convenience
wrapper points the reusable laptop VM inventory entry at the Fusion SSH target:

```bash
deploy/fusion/deploy.sh radiobox-vm
```

The wrapper auto-runs `bootstrap.yml` for a fresh guest or `update.yml` for an
existing stack, then runs the fast `deploy/satellite/health-check.sh` feedback
path. Use `deploy/fusion/deploy.sh verify radiobox-vm` when you want the slower
deep regression verification.

This installs all six Quadlet units (Gluetun, Chromium, resolver,
orchestrator, Piper, wakeword) just like the Lima target. The rendered Quadlets
still detect `/dev/snd` and emit `AddDevice=/dev/snd` plus `GroupAdd=audio`
only on audio-capable hosts.

## Wakeword configuration

Once deploy is green, switch wakeword from fixture to live mic in
`/etc/radiobox/wakeword.env`:

```
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=alsa
RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0      # match arecord -l
RADIOBOX_WAKE_CONFIDENCE=0.5             # tighten back from the fixture value once a real-voice fixture exists
```

Restart the unit:

```bash
sudo systemctl restart radiobox-wakeword.service
journalctl -u radiobox-wakeword -f
```

## Credentials and secrets

Same as the Lima path — Fusion does not change the secret surface:

- SOPS-encrypted inventory or Ansible extra vars provide `nordvpn_openvpn_user`, `nordvpn_openvpn_password`, `BBC_ID_EMAIL`, and `BBC_ID_PASSWORD`.
- `bbc-storage-state.json` is written by the resolver after the first BBC ID
  login and persists across restarts.

## Network ports

| Port | Purpose | Bound to |
|---|---|---|
| 3000 | resolver HTTP API | `127.0.0.1` (Gluetun publish) |
| 9222 | Chrome DevTools Protocol | `127.0.0.1` (Gluetun publish) |
| 8080 | orchestrator HTTP / MCP | guest LAN — laptop CLI uses this |
| 8091 | Piper TTS HTTP | `127.0.0.1` |

## Validation

The slice is done when, from the laptop:

1. `curl http://<guest>:8080/health` reports orchestrator + resolver healthy.
2. `radiobox listen sounds/wake-play-radio4.wav` still works (regression
   check on the CLI path).
3. Speaking "Hey Radiobox, play Radio 4" into the laptop mic produces:
   - a wakeword detection in `journalctl -u radiobox-wakeword`,
   - a `source=wakeword` `/listen` entry in the orchestrator span log,
   - audible Piper confirmation through the laptop speakers,
   - audible Radio 4 through the laptop speakers,
   - resolver `/state` reporting `playing` for `bbc_radio_fourfm`.
4. Wake-to-audio latency recorded (companion to slice 8's Piper measurement
   of ~2.9 s).
5. A real-voice fixture captured from the Fusion guest's mic and committed as
   the new `sounds/wake-play-radio4.wav`, with verifier ZW4's confidence
   threshold tightened.

## Known quirks

- **TCC denial is silent.** If macOS denies mic access to Fusion the guest
  capture card still enumerates; symptom is wake never firing on real
  speech while fixture mode works. Check Privacy & Security first.
- **Sound device is per-VM.** Cloning a Fusion VM does **not** copy the Sound
  device toggle — re-enable it on the clone.
- **NordVPN server choice still matters** (same as Lima): some UK exits are
  partially BBC-blocked. `nordvpn connect uk` to rotate.
- **Self-wake risk.** With laptop speakers and laptop mic in the same room,
  Piper's spoken confirmation and the BBC stream can re-trigger the wake
  word. This is exactly the reliability data the slice is meant to surface;
  capture it for the AEC mic decision (ReSpeaker XVF3800) rather than
  papering over it with a confidence bump.
- **Lima vz is still the CI driver.** Fusion is not added to CI in this slice.
