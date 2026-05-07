## Why

The Raspberry Pi 5 satellite has been provisioned at the OS level but has no Radiobox software running on it. The previous attempt at a bare-Python deployment for just the wakeword service was reverted because it created a second, divergent deployment shape. Phase 3's work has already produced a complete Podman/Quadlet stack that runs on the UTM VM — we should reuse that exact stack on the Pi, with no architectural divergence.

This unifies the deployment story: one set of container images, one set of Ansible roles, one set of Quadlet templates, two targets.

## What Changes

- The full Radiobox container stack (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword) runs on the Pi via Podman/Quadlet, exactly mirroring the UTM VM
- New `bootstrap-pi.yml` and `update-pi.yml` playbooks that drive the Pi through the same role chain (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- Pi-specific host vars (`deploy/ansible/inventory/host_vars/radiobox-pi.yml`): `ollama_base_url` pointing at the Mac Studio (`http://192.168.1.117:11434`), VPN credentials, and any Pi-specific overrides
- Existing aarch64 image build path (`podman build --platform=linux/arm64`) is reused unchanged — UTM and Pi are both arm64 targets
- USB audio passthrough auto-detected by the `image_delivery` role's existing `/dev/snd` check
- New Makefile targets: `deploy-pi`, `update-pi`, `verify-pi`, `test-pi-connection`

## Capabilities

### New Capabilities

- `pi-deployment`: Pi 5 satellite is a supported deployment target for the full Radiobox container stack, with USB audio passthrough for the wakeword and piper services and Mac-Studio-hosted Ollama as the only remote dependency

### Modified Capabilities

<!-- none — existing X-packaging specs are already target-agnostic ("guest", not "VM") -->


## Impact

- `deploy/ansible/` — new playbooks (`bootstrap-pi.yml`, `update-pi.yml`, `verify-pi.yml`); no role changes expected
- `deploy/ansible/inventory/host_vars/radiobox-pi.yml` — new file with Pi-specific config
- `Makefile` — three new targets (`deploy-pi`, `update-pi`, `verify-pi`, `test-pi-connection`)
- `crates/radiobox-orchestrator/`, `resolver/`, container source trees — no code changes required (already arm64-buildable)
- Phase 3 deployment story now spans Pi + UTM with one toolchain
