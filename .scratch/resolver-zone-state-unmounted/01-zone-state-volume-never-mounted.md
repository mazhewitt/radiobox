# `radiobox-zone-state.volume` is installed but no container mounts it — zone state lives in the resolver's ephemeral filesystem

Status: ready-for-human (code landed 2026-09-20; live check owed after the next Pi deploy: pick a zone by voice, `systemctl restart radiobox-resolver`, `/state` still reports it — then close)
Reported: 2026-09-12
Reporter: Claude (fell out of `openspec/changes/bbc-episode-navigation` design, deciding where the episode memory should persist)
Severity: medium — the living-room/kitchen zone selection is forgotten on every resolver restart or redeploy, silently

## What was found

- `deploy/ansible/roles/quadlet_install/tasks/main.yml:437-440` installs
  `radiobox-zone-state.volume` (a Quadlet `.volume` unit that creates a podman
  volume) and lists it among the units to enable (`:499`).
- `resolver/src/zone.ts:103` writes zone state to
  `RADIOBOX_ZONE_STATE_PATH ?? '/data/zone-state/zone.json'`.
- **Nothing mounts the volume.** `grep -rn "zone-state" deploy/ansible/roles/quadlet_install/templates/*.container.j2`
  matches only comments; `radiobox-resolver.container.j2` has no
  `Volume=radiobox-zone-state.volume:/data/zone-state` line, and
  `resolver.env.j2` does not set `RADIOBOX_ZONE_STATE_PATH`.

So `zone.ts` creates `/data/zone-state/` inside the container's writable layer
and the file is discarded with the container on the next `podman rm -f`
(every deploy, every restart of the unit). The `.volume` unit is dead weight.

## Why it matters

Whatever zone was last selected by voice reverts to the default (`kitchen`,
per the `zone state init failed; defaulting to kitchen` warn path at
`resolver/src/index.ts:340`) after any restart, with no log line saying so.

## Suggested fix (not decided)

Either mount the volume (`Volume=radiobox-zone-state.volume:/data/zone-state`
in the resolver Quadlet — an existing-unit tweak, `update.yml` applies it) or
drop the `.volume` unit and follow the single-file bind-mount pattern the
catalog snapshot, programmes index and (now) episode memory use. Note for the
bind-mount route: `zone.ts` writes with `writeFileSync` in place, which is
what a single-file bind mount needs (temp + rename detaches the mount — see
`resolver/src/episodeMemory.ts` `save()`).

Adding or removing a `.volume` unit is a structural change per CLAUDE.md
(`make test-from-scratch-deployment`); the mount-line-only fix is not.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer): **landed.**
  `Volume=radiobox-zone-state.volume:/data/zone-state` added to
  `radiobox-resolver.container.j2` inside the `pipewire_enabled` gate (the
  `.volume` unit only exists there), no `:Z`, mirroring the pipewire-socket
  mount; stale comment in the `.volume.j2` fixed. New
  `deploy/_lib/tests/test_zone_state_volume.py` (4 tests; two went RED before
  the edit — `'Volume=radiobox-zone-state.volume:/data/zone-state' not found`;
  two pin the mount target to `zone.ts`'s default dirname and to the unit's
  `VolumeName`). Discovery: `deploy/test-all.sh` `unittest discover -s
  deploy/_lib/tests` (212 tests now). `ansible-playbook --syntax-check` ok.
  `make test-local` red only on the satellite pytest leg with `Address already
  in use` from a concurrent test run in the same tree; that leg alone → 255
  passed. Value-only existing-unit tweak: `update.yml` applies it, no
  `test-from-scratch-deployment`. Live proof: VM (`laptop_vms` has
  `pipewire_enabled: true`) via `make deploy-vm` + `test-all`; Pi on the next deploy.
- 2026-09-20 (Claude, VM live check after `make deploy-vm`): mount is live
  (`podman inspect`: `…/volumes/radiobox-zone-state/_data -> /data/zone-state`).
  `POST /output/zone living_room` is refused on the VM (`zone_unreachable`, no
  receiver) and persists kitchen, per spec. Seeding `{"zone":"living_room"}`
  in the volume + `systemctl restart radiobox-resolver` → `GET /output/zone`
  = `{"zone":"kitchen","preference":"living_room","active":true}`: the
  preference was read back from the volume and startup reconciliation fell to
  the only present sink without overwriting it — exactly the spec's two
  scenarios. Reset to kitchen afterwards. Remaining: the Pi check with a real
  receiver after the next Pi deploy, then close.
- 2026-09-21 (Claude, Pi live check after `make update-pi`): mount is live on the
  Pi (`podman inspect radiobox-resolver` → `/data/zone-state`), `GET /output/zone`
  = `{"zone":"kitchen","preference":"kitchen","active":true}`. Still owed for
  close: pick a zone by voice, `systemctl restart radiobox-resolver`, `/output/zone`
  keeps the preference (needs a daytime session with the living-room receiver on).

- 2026-09-28 (Claude, read-only Pi check after the day's deploy + a Pi reboot): the
  volume is mounted but `radiobox-zone-state/_data` is still EMPTY (dir dated
  09-21, no file) and `/output/zone` reports the default `kitchen` — nobody has
  picked a zone by voice since the fix landed, so the reboot proves nothing. The
  live check still needs the voice pick first (say a living-room zone, then
  `systemctl restart radiobox-resolver`, then `/output/zone`).
