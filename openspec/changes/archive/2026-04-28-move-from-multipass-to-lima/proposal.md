## Why

Multipass got the laptop dev VM running quickly, but it leaves the Pi-like playback path in the wrong place: the `bbc`-resident player can only be smoke-tested with `RADIOBOX_AUDIO_OUT=null` or by adding a separate TCP audio hop back to macOS. That is the opposite of the target architecture, where the player owns the final audio sink in the same environment that resolves and fetches BBC streams.

This change moves the laptop development target to Lima so the macOS host can provide an audible sink directly to the Linux guest. It keeps Phase 3 focused on the real end-to-end shape: Tier 1, Tier 2, and Tier 3 resolution and playback all exercised from the VM/container stack that is meant to converge on the Pi, without inventing a dev-only audio transport.

## What Changes

- Replace Multipass as the canonical macOS laptop VM provider with Lima for the Radiobox dev VM.
- Standardise the laptop dev guest on a Pi-like Linux image that avoids the Ubuntu snap-specific Chromium path workarounds currently documented for Multipass.
- Update host-side bootstrap, copy, and command-execution helpers so `lima` is a first-class VM provider during initial bring-up, with SSH remaining the steady-state transport once the guest user and key are seeded.
- Require the laptop dev VM playback path to use a guest-local audio sink exposed from macOS, so `vm` playback can be heard on the laptop speaker without TCP audio forwarding.
- Preserve the existing `bbc` namespace, Gluetun, Quadlet, and loopback port-publish topology so the dev VM still mirrors the Pi container shape.

## Capabilities

### New Capabilities
None.

### Modified Capabilities
- `network-isolation`: the canonical laptop development host changes from a Multipass Ubuntu guest to a Lima-managed Linux guest, while preserving the existing root-netns versus `bbc`-netns isolation guarantees.
- `playback`: the laptop development `vm` playback path must produce audible output through the laptop speaker via the guest-local audio backend, without introducing a dev-only TCP audio relay.

## Impact

- Host-side tooling under `deploy/_lib/`, `deploy/lib/remote.sh`, `deploy/vm/`, and `deploy/satellite/` will need a Lima-aware bootstrap and transfer path instead of hard-coded `multipass exec` / `multipass transfer` flows.
- Documentation and env defaults in `DESIGN.md`, `deploy/vm/VM-REQUIREMENTS.md`, `resolver/README.md`, and related `.env` examples will need to stop assuming Ubuntu 24.04 Multipass and its snap-backed Chromium layout.
- Validation scripts will need new probes for Lima guest readiness and for the guest audio backend that the `vm` playback path depends on.
- New host dependency: Lima (`limactl`) on the macOS development machine.