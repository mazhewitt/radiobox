# `radiobox-zone-state.volume` is installed but no container mounts it — zone state lives in the resolver's ephemeral filesystem

Status: ready-for-agent (triaged 2026-09-13) — decision: **mount the existing volume** (`Volume=radiobox-zone-state.volume:<zone.ts's data dir>` in the resolver Quadlet template under `roles/quadlet_install/templates/`, NOT `deploy/satellite/quadlets/`), which is an existing-unit tweak `update.yml` applies with no structural change and keeps the `.volume` unit meaningful. Confirm the path `zone.ts` writes to before choosing the container-side mount point. Test surface: the deploy-lib text tests over the Quadlet template (precedent `deploy/_lib/tests/test_kitchen_mic_source.py`); live check = pick a zone by voice, `systemctl restart radiobox-resolver`, `/state` still reports it.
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
