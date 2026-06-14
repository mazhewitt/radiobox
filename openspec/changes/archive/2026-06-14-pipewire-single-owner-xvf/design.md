## Context

The satellite's audio engine is the rootful `radiobox-pipewire` container, which `speaker-zones` designates as the sole owner of the XVF3800 USB card (`hw:CARD=Array`, VID:PID `2886:001a`). On `radiobox-pi`, a **second** PipeWire runs uninvited: the host login-session stack (`pipewire`, `pipewire-pulse`, `wireplumber` under the service user, UID 1000) started by an **autologin console session** (`seat0`/`tty1`). That session is **not provisioned by Ansible** — `grep` over `deploy/` finds no `autologin`/`getty`/`lightdm` config — so it is pre-existing host state from the base Raspberry Pi OS image.

The XVF's ALSA PCM is exclusive-open per direction. On any USB re-enumeration (e.g. the `2026-06-14` `-71`/EPROTO event) or reboot, the two daemons race. When the host session wins, the container engine spin-loops on `front:2c/2p: No such device` (~600/sec) or holds a `kitchen` sink node it can never bind to the hardware, so every producer (`piper /speak`, `mpv`, `pw-play --target kitchen`) hangs or plays into a void — while reporting success. Live diagnosis on `radiobox-pi` (2026-06-14) confirmed: `sudo fuser -v /dev/snd/controlC2` showed `wireplumber` owned by UID 1000 holding the card.

The live fix that worked: `systemctl --user stop` **and `mask`** the five host PipeWire units (`pipewire.socket`, `pipewire-pulse.socket`, `pipewire.service`, `pipewire-pulse.service`, `wireplumber.service`), then restart the container engine and producers. Stopping alone was insufficient — **socket-activation kept reviving the daemon** between the stop and the container's re-acquire; masking the `.socket` units is what made it stick. Verified by `pw-play --target kitchen` → XVF PCM `state: RUNNING` with `hw_ptr` advancing, `piper /speak` returning in ~4s (not an 18s hang), and audible TTS. The mask persists across reboot via `~/.config/systemd/user/<unit> → /dev/null`, but it lives only in host state and is undone by a from-scratch re-provision. This change moves it into Ansible.

## Goals / Non-Goals

**Goals:**
- Make the `radiobox-pipewire` container the uncontested, exclusive owner of the XVF3800 on Pi targets, guaranteed by provisioning and idempotent across re-runs.
- The single-owner invariant survives **reboot** and **USB re-enumeration** (kitchen audio remains playable).
- A deploy/verify check fails loudly if a non-container process holds `/dev/snd/controlC2`.
- Defence-in-depth: the engine self-heals after an XVF re-enumeration instead of wedging.

**Non-Goals:**
- Fixing the A10 MkII speaker instability (crashed reachable-but-silent then offline on 2026-06-14; recovered by physical power-cycle). Noted for separate follow-up.
- Changing the in-container PipeWire/WirePlumber topology, the zone routing, or any Rust/TS/Python service code.
- Providing host-console desktop audio on the Pi (the satellite is headless; all audio is in the container).
- Touching the dev VM (`radiobox-vm` has no XVF; the change is gated to where the device is present).

## Decisions

### D1 — Neutralize the host-session PipeWire by masking its units (primary mechanism), not by disabling autologin

Mask the five user units (`pipewire.service`, `pipewire-pulse.service`, `wireplumber.service`, **and** `pipewire.socket`, `pipewire-pulse.socket`) for the service user on Pi targets. Masking the `.socket` units is mandatory — without it, socket-activation revives the daemon and the race returns (proven live).

*Why over disabling autologin:* masking is targeted and deterministic — it removes only the XVF-grabbing daemon, leaves the console login untouched, and has an obvious, greppable on-disk footprint. Disabling autologin is broader, its provenance is unknown (not in our repo), and it risks unrelated console behavior. Autologin-disable is recorded as a documented fallback in Open Questions, not the chosen path.

### D2 — Implement the mask as user-owned symlink files, not a live `systemctl --user` call

Create `/home/<svc_user>/.config/systemd/user/{pipewire,pipewire-pulse,wireplumber}.service` and `{pipewire,pipewire-pulse}.socket` as symlinks to `/dev/null`, owned by the service user (file/`ansible.builtin.file` with `state: link`, `force: true`). This is exactly what `systemctl --user mask` produces, but it is deterministic and **does not require a running user D-Bus session or `XDG_RUNTIME_DIR`** at provision time (Ansible often runs with no active user session). For immediate effect on an already-running box, the role additionally stops any live instance (`loginctl terminate-user <svc_user>` or a best-effort `systemctl --user stop`, `failed_when: false`); the mask guarantees it stays down after the next session/reboot regardless.

### D3 — Gate to Pi-class hosts via the existing XVF-presence fact, no host-name branching

Reuse the `xvf3800_init` role's existing `_xvf3800_present` fact (`lsusb -d 2886:001a` + `xvf3800_init_enabled`). The masking tasks run only where the XVF is detected — so the dev VM and any non-XVF host are untouched, honoring the `pi-deployment` rule that no role carries `when: inventory_hostname == 'radiobox-pi'` branches. The tasks land in `xvf3800_init` (the natural home for XVF host-side configuration) rather than a new role, to avoid role sprawl.

### D4 — udev self-heal on XVF re-enumeration (defence-in-depth)

Extend the role's existing udev rule file (`85-radiobox-xvf3800.rules`, today only disables USB autosuspend) with an `ACTION=="add"` rule keyed on `2886:001a` that fires a decoupled restart of the engine off the udev worker:
`RUN+="/usr/bin/systemd-run --no-block /bin/systemctl restart radiobox-pipewire.service"`.
This catches the case where a re-enumeration leaves the container engine wedged even with no host contention (observed: PipeWire's ALSA monitor did not always re-acquire on its own). The **producer re-sync** subtlety (piper/mpv/librespot held stale engine connections and hung after an engine restart) is the main open risk here — see D5 and Open Questions.

### D5 — Verify single-ownership at deploy time

Add a `verification`-role check: assert that the only holder of `/dev/snd/controlC2` is the container's PipeWire, and that `systemctl --user is-enabled pipewire.service` reports `masked`. Fail the verify run otherwise. This turns "the contention came back" into a red deploy instead of silent kitchen-audio loss.

## Risks / Trade-offs

- **Masking breaks host-console desktop audio on the Pi** → Acceptable and intended; the satellite is headless and all audio is containerized. Documented as a Non-Goal.
- **udev engine-restart leaves producers connected to a dead engine** (they hang, as seen live) → The udev action may need to restart the producer set too, or producers need a `BindsTo=`/`PartOf=` relationship to the engine. Treated as defence-in-depth; if the producer-resync can't be made reliable in this change, ship D1–D3 (the actual fix) and split D4 out. The healthcheck-driven self-heal in `container-self-healing` partially covers wedged producers already.
- **This is bootstrap/host-state provisioning** (mask symlinks, possibly autologin, udev) → per the testing policy this likely requires `make test-from-scratch-deployment`, not just `make test-all`. Confirmed in tasks; the dev VM can't exercise the XVF path, so final proof is a Pi deploy + reboot + replug.
- **Masking as symlink-files could drift from a future `systemctl --user mask` semantics change** → Low risk; the `→ /dev/null` symlink contract is stable and is what `mask` has produced for years.

## Migration Plan

1. Land D1–D3 (mask units via symlink files + stop live instance), gated on `_xvf3800_present`.
2. Add D5 verification check.
3. Add D4 udev self-heal (or split to a follow-up if producer re-sync is unreliable).
4. Deploy to the Pi. Because masking is host-state, run `make test-from-scratch-deployment` for the structural parts; then on the Pi: reboot and confirm `radiobox-pipewire` wins the XVF (verify check green, audible TTS); then physically replug the XVF and confirm recovery.
5. **Rollback:** `systemctl --user unmask` the five units (or delete the symlinks) and re-enable, then reboot. The live mask already applied on `radiobox-pi` is forward-compatible with this change (same end state).

## Open Questions

- **Producer re-sync (D4):** is restarting `radiobox-pipewire` enough, or must the udev rule also restart piper/librespot/airplay/wakeword/resolver? Should producers gain `PartOf=radiobox-pipewire.service` so systemd cascades the restart? Resolve before committing D4; D1–D3 don't depend on it.
- **Mechanism choice (D1 vs autologin):** confirm masking is preferred over disabling the autologin `getty@tty1`/`seat0` session. Default: mask. Revisit only if the console session turns out to be needed for something.
- **Scope of `test-from-scratch-deployment`:** confirm whether the mask-symlink + udev tasks count as "structural bootstrap" requiring the from-scratch run, or whether they re-apply every deploy and `make test-all` suffices.
