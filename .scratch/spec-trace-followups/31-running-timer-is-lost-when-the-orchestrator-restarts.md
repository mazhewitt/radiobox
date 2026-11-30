# A running timer is lost when the orchestrator container restarts

Status: ready-for-agent (2026-11-24 — one cause, confirmed on the dev VM; the fix is deploy configuration plus one render test)
Priority: medium (major in kind: a timer someone set never fires; needs an orchestrator restart during the timer to happen)
Reported: 2026-11-24
Reporter: claude (test-gap lanes run 4, unit D058; confirmed by the main session on `radiobox-vm`)

## Symptom

Not reported in use. It would look like this: someone sets a 20-minute timer;
the orchestrator restarts inside those 20 minutes (a deploy, a crash and
systemd restart, a reboot); the timer never chimes and "how long is left"
says there is no timer.

## Cause

The timer state file defaults to `/var/lib/radiobox/timer.json`
(`crates/radiobox-orchestrator/src/config.rs:317-319`). Nothing under
`deploy/` sets `RADIOBOX_TIMER_STATE_PATH`. The orchestrator Quadlet
(`deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2`)
mounts `activations`, `spotify`, `reclaim`, `lights.yaml`, `hue` and
`whatsapp-state` under `/var/lib/radiobox`, but not the directory itself, so
`timer.json` is written to the container's writable layer. The unit recreates
the container on every start (`PodmanArgs=--replace`, `:53`;
`ExecStartPre=-/usr/bin/podman rm -f radiobox-orchestrator`, `:77`). After a
restart `timer_service.load_from_disk()` (`src/server.rs:479`) finds no file
and starts empty.

Checked on the dev VM, 2026-11-24: inside the running container
`/var/lib/radiobox` is not a mount point; only those six paths are.

The reload code itself is right and tested (`timer.rs`); only the deployed
path is not persistent.

## What the spec says

`voice-timers/timer-survives-a-quadlet-redeploy`
(`openspec/specs/voice-timers/spec.md:233`): after the orchestrator container
is restarted (for example by `make deploy-pi`) the orchestrator reloads the
timer state and the timer goes on counting down.

## Build

1. A persistent host directory for timer state, mounted into the container:
   `Volume=/var/lib/radiobox/timers:/var/lib/radiobox/timers:Z` in the Quadlet
   template (edit `quadlet_install/templates/*.j2`, not
   `deploy/satellite/quadlets`).
2. An Ansible `file` task that creates the host directory with the mode the
   sibling state directories use. Rootful Podman does not create a missing
   bind-mount source.
3. `RADIOBOX_TIMER_STATE_PATH=/var/lib/radiobox/timers/timer.json` in
   `orchestrator.env.j2`.
4. A `verify` check that the path is on a mount, if the verification role has
   a natural place for it.

## Test surface

- First, failing: a render or parse test in `deploy/_lib/tests/` that the
  timer state path the env template sets lies under a `Volume=` destination
  of the orchestrator Quadlet, and that a task creates that host directory.
- Then a startup test through `ServerState::new_with_lights` with a pre-seeded
  `cfg.timer_state_path` to prove the reload clause (120 s remaining, 15 s of
  downtime, 105 s left).
- On the dev VM: set a timer, `systemctl restart radiobox-orchestrator`, ask
  how long is left. This is the step that proves the fix; run it after
  `make deploy-vm`.

Mutation-test the new tests, tag them with the scenario id, record them with
`python3 scripts/spec_trace.py apply` and `promote --method mutation`, and
remove the scenario's line from `.scratch/spec-traceability/SET-ASIDE.tsv`.

Adding a `Volume=` to an existing unit is re-applied by `update.yml` on every
deploy, so `make test-from-scratch-deployment` is not needed; `make deploy-vm`
then `make test-vm` is.

## Comments

**2026-11-30 (claude): the preferences file has the same cause.** Seen while building
the shopping item check: neither `/var/lib/radiobox/timer.json` nor
`/var/lib/radiobox/preferences.json` (weather preferences) is on a mounted path in the
orchestrator container, and on the Pi neither file exists after today's deploy
(`ls /var/lib/radiobox/` inside the container, 2026-11-30). Both are lost when the
container is recreated. The shopping change added its own mount
(`/var/lib/radiobox/shopping`); one small state mount for these two files would close
this ticket and the preferences loss together.
