# Deploy: per-service enumeration in five places, four verification surfaces, duplicated group_vars blocks

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: medium (adding a service = 5+ edit sites; drift is the failure mode)

## 1. quadlet_install is 24 copy-pasted template tasks + 7 near-identical volume templates

`roles/quadlet_install/tasks/main.yml` (554 lines, 51 tasks): every install
task is the same 9 lines varying only in src/dest/when/notify; handlers are 12
near-identical restart blocks; the seven `.volume.j2` files differ only in
Description/VolumeName. `service_lifecycle` (289 L) and `verification` (622 L)
repeat the same per-service enumeration again — adding a service means editing
five places.
**Direction:** drive installs/handlers from one `radiobox_units` list with
`loop:`.

## 2. Four overlapping verification surfaces

`roles/verification/tasks/main.yml:299` shells out to
`deploy/satellite/verify.sh` (1217 L) and then re-implements ~20 of the same
checks natively; `health-check.sh` (694 L) re-declares the same unit names and
health URLs; `vm/smoke_test.py` is a fourth. (`verify.sh` is a 46-edge graphify
god node.)
**Direction:** one probe implementation (the shell one Ansible already calls);
the role asserts on its output.

## 3. group_vars duplication

`radiobox_lights_zones` (~90 lines, 11 zones incl. two Shelly IPs) is verbatim
in both `pi.yml` and `laptop_vms.yml`, each commenting they must match.
Likewise `bbc_bridge_packages`, `base_packages`, resolver host/port/CDP vars,
gluetun vars — `pi.yml` literally comments "mirror laptop_vms".
**Direction:** move shared blocks to `group_vars/all.yml`; keep only genuine
per-group overrides. (Knob-default layering is tracked in survey issue 09 §3.)

## 4. Two parallel remote-execution libraries + 13 copy-pasted e2e preambles

`deploy/lib/remote.sh` (bash, used by verify/health/13 e2e tests) and
`deploy/_lib/remote.py` (python, used by bootstrap/smoke) each define their own
"which VM target" resolution — they can drift. Every
`deploy/satellite/tests/*.sh` repeats the same 8-line preamble; the play/stop
and wake trios differ mainly in which WAV they push.
**Direction:** remote.sh shells out to the python resolver for target
resolution; a shared `_e2e_lib.sh` turns each scenario into ~30 lines.
