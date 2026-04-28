## Context

The current laptop development path is a Multipass-managed Ubuntu 24.04 guest. That choice leaks into the repository in three ways: host-side tooling is hard-coded to `multipass exec` / `multipass transfer`, documentation carries Ubuntu- and snap-Chromium-specific workarounds, and the dev-audio story is intentionally degraded because the guest cannot drive the laptop speaker in the same way the Pi will drive its local speaker.

The target architecture in [DESIGN.md](/Users/mazdahewitt/projects/Radiobox/DESIGN.md) is now clear: the dev VM is supposed to behave like pre-Pi hardware, with the same `bbc` network namespace, Gluetun-owned UK egress, Quadlet-managed containers, and VM-side playback path that later lands on the Pi. This change is about the substrate needed to make that credible on the MacBook laptop. It does not redesign playback ownership; it supplies a laptop VM that can support both the current `RADIOBOX_PLAYBACK_TARGET=vm` path and the planned resolver-owned / `bbc`-resident playback path.

Affected surfaces are concentrated in `deploy/_lib/`, `deploy/lib/remote.sh`, `deploy/vm/`, `deploy/satellite/`, `resolver/.env*`, `resolver/README.md`, and the VM-facing requirements/docs.

## Goals / Non-Goals

**Goals:**
- Make Lima the canonical macOS laptop VM provider for Radiobox development.
- Standardise the laptop guest on a Pi-like Linux image that avoids the current Ubuntu snap-Chromium special cases.
- Provide a guest-local audio backend that VM-side playback can use to produce audible output on the laptop speaker without a TCP audio relay.
- Preserve the existing `bbc` netns, Gluetun, Quadlet, and loopback port-publish topology so the dev VM still exercises the same network shape as the Pi.
- Keep the daily developer workflow converged on SSH after bootstrap, even if pre-SSH bootstrapping uses `limactl`.

**Non-Goals:**
- Rewriting the orchestrator/resolver playback contract. This change must work with the current `vm` target and remain compatible with `resolver-owns-playback`.
- Changing the Pi deployment topology or introducing a host-macOS playback fallback.
- Adding a cross-host TCP audio service, Pulse tunnel, or similar dev-only transport.
- Supporting Multipass and Lima indefinitely as equal first-class options.

## Decisions

### 1. Replace Multipass with Lima for the laptop dev VM

Use Lima as the single canonical macOS VM substrate and remove Multipass-specific paths once the Lima flow is verified.

Why:
- The current problem is not just provisioning convenience; it is that Multipass leaves the dev VM unable to exercise the final audio path cleanly.
- Lima gives us a macOS-native VM workflow while still letting the guest remain a normal Linux machine with SSH, Podman, systemd, and the same container/netns layout we already have.
- Keeping both providers would double maintenance across bootstrap scripts, copy helpers, tests, and docs for no long-term benefit.

Alternatives considered:
- Stay on Multipass and keep `RADIOBOX_AUDIO_OUT=null`: rejected because it preserves the current blind spot exactly where Tier 3 playback risk is highest.
- Stay on Multipass and add TCP audio forwarding back to macOS: rejected because it creates a dev-only failure surface the Pi will never have.
- Skip VM parity and wait for Pi hardware: rejected because it blocks end-to-end iteration on the stack we are actively building now.

### 2. Standardise the laptop guest on Debian arm64

Use a Debian arm64 Lima guest as the canonical laptop image, keeping it as close as practical to the Pi target and to the existing container images.

Why:
- The repo already carries Ubuntu-Multipass-specific Chromium workarounds (`/snap/...`) that disappear on Debian's normal `/usr/bin/chromium` packaging.
- Debian is a closer fit to the long-term Pi/container target than a snap-heavy Ubuntu guest.
- This reduces one whole class of host-specific debugging from the browser/runtime path.

Alternatives considered:
- Ubuntu under Lima: workable, but it keeps the snap-specific Chromium path and the surrounding documentation burden.
- A generic "any distro" contract: rejected because the change is specifically about reducing substrate variance, not widening it.

### 3. Split bootstrap transport from steady-state transport

Use `limactl` only for first-boot lifecycle operations and pre-SSH copy/command execution. Once the guest user/key is seeded, keep the steady-state deploy/push loop on SSH, matching the Pi-oriented workflow.

Why:
- The repo already converges on SSH after Multipass bootstrap; keeping that invariant avoids needless churn in `deploy/push-*.sh` and the operator mental model.
- A thin provider abstraction lets us swap the pre-SSH transport without rewriting every guest command path twice.
- SSH is still the right steady-state contract for the Pi and any non-laptop guest.

Alternatives considered:
- Use `limactl shell/copy` everywhere: rejected because it would make the Lima path diverge from the Pi path again.
- Use SSH from the first step: rejected because initial guest bring-up and key seeding are precisely where a provider-native control path is useful.

### 4. Treat guest audio as a verified runtime prerequisite

The laptop dev VM must expose a guest-local audio backend that VM-side playback can consume directly. The implementation may be a virtio/ALSA device or a PipeWire/Pulse socket mount into the playback container, but it must stay local to the guest/container boundary and must not cross the host boundary over TCP.

Why:
- The user-visible requirement is audible playback from the laptop speaker while keeping the BBC-sensitive player inside the VM/container topology.
- Requiring a verified local backend preserves the same broad failure shape as the Pi: playback, routing, and audio sink remain co-located.
- The exact backend can differ between laptop dev and Pi hardware so long as the contract is the same: mpv inside the VM/container talks to a local audio endpoint.

Alternatives considered:
- Keep `RADIOBOX_AUDIO_OUT=null` as the default even on Lima: rejected because it does not solve the motivating problem.
- Expose host audio over TCP: rejected for the same reason as Decision 1.
- Run mpv on macOS outside the VM: rejected because Tier 3 exclusives must remain exercisable from the `bbc`-resident playback path.

### 5. Keep the network and container topology unchanged

This change swaps the VM provider, not the runtime architecture. `deploy/satellite/setup.sh`, Gluetun, `/var/run/netns/bbc`, the Quadlet units, and the loopback port-publish model remain authoritative.

Why:
- The value of the migration is higher fidelity to the Pi target, not a new dev topology.
- Keeping topology stable isolates risk to host/bootstrap concerns and guest audio.
- The active `resolver-owns-playback` change can then consume the new substrate without having to re-open host-provider decisions.

Alternatives considered:
- Collapse parts of the stack back into root netns or onto macOS during the migration: rejected because it would erase the very parity this change is meant to improve.

## Risks / Trade-offs

- [Lima audio backend is not identical to Pi ALSA] → Mitigation: specify a behavioral contract (guest-local, container-consumable, host-audible) instead of requiring one exact device shape; add an explicit mpv-backed probe during verification.
- [Host-side migration touches many scripts and tests] → Mitigation: introduce the provider abstraction first, convert bootstrap/push flows second, then delete Multipass code once Lima is passing.
- [IP discovery and guest lifecycle differ from Multipass] → Mitigation: use `limactl` for bootstrap lifecycle and persist the resulting SSH host/user details into the same env locations the current tooling already reads.
- [Change stacks with `resolver-owns-playback`] → Mitigation: keep this change substrate-only; require the chosen audio backend to work for both current VM playback and future `bbc`-resident playback.
- [Debian guest drifts from the eventual Pi image] → Mitigation: keep `deploy/vm/setup.sh` and `deploy/satellite/setup.sh` authoritative, and prefer Debian packages/config that match the container runtime assumptions already in the repo.

## Migration Plan

1. Add a Lima helper layer (`deploy/_lib/lima.py` or equivalent) and extend the remote-helper abstractions to understand `lima` alongside steady-state SSH.
2. Create a Lima bootstrap entry point and guest definition, bring up a Debian arm64 guest, and seed the same SSH/user/env outputs the current Multipass bootstrap writes.
3. Spike and codify the guest audio path: prove that VM-side mpv can reach the laptop speaker without TCP, then teach the verifier to fail fast if that backend is absent.
4. Port `deploy/satellite/setup.sh`, image-push helpers, and verification/docs off Multipass assumptions and onto the Lima-backed guest.
5. Remove Multipass-specific scripts, tests, docs, and `.env` guidance once the Lima workflow is green.

Rollback strategy:
- If the Lima audio spike fails to yield a stable guest-local backend, stop before deleting Multipass helpers. The repository can temporarily keep the current Multipass path while the change remains un-applied.

## Open Questions

- Q1 spike result: `vz` on Debian still has no ALSA surface (`/dev/snd` absent). `qemu` with Lima `audio.device=coreaudio` presents an HDA controller, but the default Debian genericcloud kernel (`linux-image-cloud-arm64`) lacks `snd_hda_intel`. After installing and booting the full `linux-image-arm64` kernel in the qemu guest, ALSA devices appear (`/dev/snd/controlC0`, `pcmC0D0p`; `/proc/asound/cards` shows `HDA Intel`) and `sudo aplay -l` enumerates a playback device (`card 0, device 0: Generic Analog`). The guest-local audio contract for macOS development is therefore: Lima `qemu` + full Debian arm64 kernel modules + ALSA userspace, with no TCP audio relay.
- Which Lima configuration gives the cleanest guest-local audio contract on macOS: a virtio-sound / ALSA device, or a guest PipeWire/Pulse socket that the playback container mounts?
- Should the bootstrap entry point become a generic `deploy/vm/bootstrap_vm.py`, or should the migration land first as `bootstrap_lima_vm.py` and rename only after the old path is deleted?
- Do we want one dedicated Lima instance for Radiobox, or a reusable base image/template that other ARM64 Linux experiments can share on the laptop?