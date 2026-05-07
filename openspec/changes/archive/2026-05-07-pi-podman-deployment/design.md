## Context

The UTM VM has the full Radiobox container stack via Phase 3's Podman/Quadlet work. The Pi 5 satellite is a second deployment target with the same set of capabilities but different physical hardware (USB mic, on-board speaker output, real-world room acoustics). The existing `deploy/ansible/` tree was already designed with the Pi in mind — there's a `pi` host group in inventory and arm64 image builds (UTM on Apple Silicon Mac is also arm64). The blockers to actually deploying have been: (a) inventory wiring to a real host, (b) Pi-specific host_vars, and (c) playbooks targeted at the `pi` group.

## Goals / Non-Goals

**Goals:**
- Pi runs the full container stack: gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword
- Reuse every existing Ansible role unchanged
- Reuse every existing Quadlet template unchanged
- Reuse the existing arm64 image build pipeline unchanged
- Pi-specific config lives in `host_vars/radiobox-pi.yml` and Pi-group vars
- Pi `make deploy-pi` is idempotent and parallels `make deploy-utm` operationally

**Non-Goals:**
- No code changes to any container image (orchestrator, resolver, wakeword, piper, chromium)
- No new Ansible roles
- No changes to Quadlet templates
- Not retiring the UTM target — UTM stays for development and side-by-side testing
- Not provisioning the Pi base OS (already done; Pi OS Lite + SSH key + sudo + WiFi)
- Not migrating Ollama to the Pi (stays on Mac Studio)

## Decisions

**Use the existing `bootstrap.yml` / `update.yml` / `verify.yml` with `--limit pi`, not new Pi-specific playbooks**
The current playbooks already accept `target` via `hosts: "{{ target | default('laptop_vms') }}"`. We can run them against the `pi` group with `--limit pi -e target=pi` (or by passing the group directly). Adding Pi-specific playbooks would duplicate logic. The Makefile target wraps this invocation.

**arm64 image builds work unchanged**
The `image_delivery` role already runs `podman build --platform=linux/arm64`. The Mac (Apple Silicon) builds arm64 natively. The Pi consumes the resulting tarball over rsync. UTM and Pi both use the same image cache under `.cache/radiobox/images/`.

**USB audio passthrough is auto-detected**
The `image_delivery` role probes for `/dev/snd` on the target and sets `_audio_device_directive` and `_wake_audio_group_directive` accordingly. The `quadlet_install` template renders these into the wakeword and piper Quadlets. The Pi's USB mic (Chat 50 today, ReSpeaker XVF3800 when it arrives) appears as part of `/dev/snd` and gets passed through. No code changes needed.

**Pi `host_vars/radiobox-pi.yml` carries the Pi-specific config**
- `ollama_base_url`: `http://192.168.1.117:11434` (Mac Studio, the only remote service)
- `wake_capture_device`: ALSA device string for the connected mic (e.g. `plughw:CARD=C50,DEV=0` for the Chat 50, or via the udev-rule symlink once that's in place)
- `wake_enabled`: `"true"`
- VPN credentials: same SOPS pattern as UTM, but in Pi-specific encrypted vars

**Gluetun runs on the Pi too**
The user is in Switzerland; BBC content is geo-blocked. The Pi resolver/chromium need a UK egress, so Gluetun stays in the stack. The `gluetun_netns` role works the same way regardless of host.

## Risks / Trade-offs

Container build cache shared between UTM and Pi controllers → Mitigation: image tags include git SHA, so each commit invalidates cache; both targets use the same arm64 build, so no architectural conflict. Risk is theoretical for now.

Pi has different physical audio device than UTM (UTM's null sink vs Pi's real USB mic) → Mitigation: `wake_capture_device` host var differs per target; the Quadlet template renders the same regardless.

Pi network is the home LAN (`Aduki-IOT` WiFi or wired); UTM is the Mac Studio's virtual NAT (`192.168.64.x`). The orchestrator container `Network=host` means it binds to the Pi's LAN IP, not 127.0.0.1. → Mitigation: orchestrator listens on `0.0.0.0:8080`; clients on the same LAN can reach it. The wakeword container also uses `Network=host` so `localhost:8080` from inside the wakeword container points to the orchestrator on the same Pi.

Gluetun on the Pi may conflict with the host network if not isolated → Mitigation: Gluetun already runs in its own network namespace via the `gluetun_netns` role; the BBC chromium and resolver containers join that namespace. The orchestrator and wakeword stay on host network.

Two Radiobox stacks running simultaneously (UTM + Pi) might both try to register Ollama clients → Risk is low — Ollama tolerates multiple clients. No mitigation needed.

## Migration Plan

1. Add Pi-specific host_vars (`host_vars/radiobox-pi.yml`) with `ollama_base_url`, `wake_capture_device`, `wake_enabled`
2. Encrypt Pi VPN credentials into `group_vars/pi.sops.yml` (same OpenVPN config as UTM since the user is in the same physical location)
3. Run `make deploy-pi` (wraps `ansible-playbook bootstrap.yml --limit pi`)
4. Verify with `make verify-pi` — all six services healthy

Rollback: `ssh mazhewitt@radiobox-pi.local 'sudo systemctl stop radiobox-*'` stops everything; the Pi state is contained under `/etc/containers/systemd/`, `/etc/radiobox/`, `/var/lib/radiobox/`, `/opt/radiobox/`. `bash deploy/satellite/health-check.sh` works unchanged on the Pi.

## Open Questions

- **VPN provider on the Pi**: same NordVPN dedicated IP that UTM uses, or a separate one? Single IP probably fine for two clients on the same physical network (BBC sees one IP either way).
- **Resolver Lima testing**: the Pi adds a third deploy target after UTM and Lima. Whether the existing `test-from-scratch-deployment` should also exercise the Pi path is a separate decision.
