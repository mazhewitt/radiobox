## Why

The `speaker-zones` spec already requires that "PipeWire is the sole owner of the XVF3800 card", but nothing **enforces** it on the Pi. The Pi runs a second, unmanaged PipeWire — the host login-session stack (`pipewire`/`wireplumber`/`pipewire-pulse` under the service user, auto-started by an autologin console session on `seat0`/`tty1`). Because the XVF's USB PCM is exclusive-open per direction, after any USB re-enumeration or reboot the host daemon can win the race for the card. The `radiobox-pipewire` container then either spin-loops on `front:2c/2p: No such device` or keeps a `kitchen`-sink node that can never open the ALSA device, so every play (`piper /speak`, `mpv`, `pw-play --target kitchen`) hangs or goes silent — while the graph looks healthy (`audio_out:pipewire success`). The user-visible result is total kitchen audio loss / no spoken answers, and it recurs on every reboot.

This was diagnosed and mitigated live on `radiobox-pi` on 2026-06-14 by masking the host PipeWire units, but that fix lives only in host state — a from-scratch re-provision re-introduces the bug. This change makes single-ownership a guaranteed, provisioned invariant. It is a Phase 2 production-reliability fix for the satellite audio path.

## What Changes

- **Provision the Pi so the `radiobox-pipewire` container is the uncontested, exclusive owner of the XVF3800 card.** On Pi-class targets, Ansible SHALL neutralize the host-session PipeWire stack (mask `pipewire`, `pipewire-pulse`, `wireplumber` and their sockets for the service user) and/or remove the autologin console session that spawns it. Idempotent; survives reboot.
- **Harden the `speaker-zones` sole-ownership invariant** so it is observable and verified to hold across reboot and USB re-enumeration: kitchen audio must work after a reboot and after the XVF re-enumerates, with no second daemon claiming the card.
- **Defence-in-depth (secondary, DEFERRED): self-heal the engine on XVF re-enumeration** — a udev rule (keyed on `2886:001a` add) to restart `radiobox-pipewire` so a re-enumeration cleanly re-acquires the card. Deferred out of this change to `.scratch/xvf-udev-self-heal-producer-resync/`: its open question (must the producers cascade-restart too?) needs a destabilizing live-Pi measurement, and the live evidence is that producers hang after an engine restart — so the rule must not ship until producer re-sync is reliable. Masking (above) already removes the *contention* cause of re-enumeration wedges.
- Add a deploy-time/verification check that fails loudly if a non-container process holds `/dev/snd/controlC2` (i.e. the contention has reappeared).

Out of scope: the separately-flaky A10 MkII speaker hardware (observed crashing to reachable-but-silent then fully offline on 2026-06-14, recovered by a physical power-cycle) — noted for follow-up, not addressed here.

## Capabilities

### New Capabilities
<!-- none — this hardens existing capabilities rather than introducing a new one -->

### Modified Capabilities
- `pi-deployment`: provisioning SHALL guarantee the `radiobox-pipewire` container is the exclusive owner of the XVF3800 by neutralizing the host-session PipeWire stack on Pi targets, and a deploy-time check SHALL fail loudly on ownership contention. (The udev self-heal rule for XVF re-enumeration is deferred to a follow-up — see What Changes.)
- `speaker-zones`: the existing "PipeWire is the sole owner of the XVF3800 card" invariant is strengthened — no second PipeWire daemon may claim the card, and the invariant SHALL hold (kitchen audio playable) across reboot and USB re-enumeration.

## Impact

- **Deployment:** `deploy/ansible/` — `xvf3800_init` role (or a small new `pi_audio_host` role) gains tasks to mask the host-session PipeWire units for the service user and/or disable autologin; plus a udev rule file and the `controlC2`-ownership verification check (`verify.yml`). Gated to Pi-class hosts (where the XVF exists); no effect on the dev VM (`radiobox-vm` has no XVF).
- **Runtime:** removes the second PipeWire daemon on the Pi; the container engine becomes the single, uncontested XVF owner. No code changes to Rust/TS/Python services.
- **Bootstrap surface:** masking units / disabling autologin is host-state provisioning (role/`bootstrap` territory), so this likely needs `make test-from-scratch-deployment` per the testing policy — to be confirmed in tasks.
- **Affected specs:** `pi-deployment`, `speaker-zones`. Related (unchanged) context: `xvf-audio-profile`, `container-self-healing`, `device-health`.
