## 1. Lima substrate

- [x] 1.1 [vm] Spike the Lima guest configuration on macOS and record the guest-local audio contract that reaches the laptop speaker without TCP forwarding.
- [x] 1.2 [vm] Add a Lima helper layer to `deploy/_lib/` and the remote-command abstractions so bootstrap flows can use `limactl` before SSH is ready.
- [x] 1.3 [vm] Create the Lima bootstrap entry point, seed the guest SSH user/key/env outputs, and switch the canonical laptop VM image to Debian arm64.

## 2. Provisioning and deploy flow

- [x] 2.1 [satellite] Update `deploy/satellite/setup.sh` and related guest provisioning helpers to target the Lima-backed guest without changing the `bbc` netns / Gluetun / Quadlet topology.
- [x] 2.2 [vm] Update `deploy/lib/remote.sh`, the image push scripts, and VM deploy helpers to remove hard-coded `multipass exec` / `multipass transfer` branches in favor of Lima bootstrap plus steady-state SSH.
- [x] 2.3 [vm] Delete obsolete Multipass-only helpers, tests, and entry points once the Lima workflow passes end-to-end.

## 3. Audio and verification

- [x] 3.1 [vm] Wire the chosen guest-local audio backend into the current VM playback path and capture the container/device mount contract needed by the future `bbc`-resident playback path.
- [x] 3.2 [satellite] Extend verification to fail fast when the Lima guest lacks the required local audio backend and to probe VM-side playback prerequisites explicitly.
- [x] 3.3 [vm] Validate Tier 1/2 playback on the Lima guest and run a `bbc`-side mpv smoke probe that proves the future exclusive-playback container can reach the same audio backend.

## 4. Documentation and cleanup

- [x] 4.1 [vm] Update `DESIGN.md`, `deploy/vm/VM-REQUIREMENTS.md`, `resolver/README.md`, and env examples to describe Lima as the canonical laptop dev VM path.
- [x] 4.2 [vm] Remove stale Multipass references from operator guidance, comments, and test fixtures that no longer match the Lima-based workflow.