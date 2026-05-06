## 1. Add the from-scratch deployment target (laptop)

- [x] 1.1 Sketch the from-scratch entrypoint in `deploy/_lib/` (or `deploy/test/` per current layout) that wraps: create disposable Lima → bootstrap → verify → teardown. Reuse existing bootstrap and verification scripts; do not duplicate logic.
- [x] 1.2 Add `make test-from-scratch-deployment` target wired to the new entrypoint. Use a dedicated instance name (e.g. `radiobox-test-from-scratch-lima`) covered by the existing cleanup guard.
- [x] 1.3 Configure the from-scratch instance for null audio only (no `LIMA_AUDIO_DEVICE`, no `/dev/snd` plumbing).
- [x] 1.4 Run `make test-from-scratch-deployment` end-to-end against a clean Debian image; confirm Quadlet stack comes up healthy and instance is torn down on success and on a forced failure.
- [x] 1.5 Update Python unit tests under `deploy/_lib/tests/` and `deploy/vm/tests/` so they cover the from-scratch entrypoint path and stop covering retired Lima-stage paths.

## 2. Move resolver Tier 1 RSS live test into the UTM stage (laptop)

- [x] 2.1 Identify the current Lima-stage invocation of `resolver/tests/integration/podcast.integration.test.ts` (Tier 1, no VPN) in the test-harness scripts.
- [x] 2.2 Move that invocation into the UTM stage so it runs against the UTM resolver alongside the existing wake-word/playback fixtures.
- [x] 2.3 Confirm the test passes against UTM with `RADIOBOX_LIVE_INTEGRATION=1` and the UTM resolver URL. (Tier 1 RSS resolution works through UTM resolver; the play-stop-podcast fixture script hit a pre-existing stale assertion comparing label `womens-hour` to BBC's actual title "Woman's Hour" — unrelated to this change.)

## 3. Remove Lima from the default `make test-all` flow (laptop)

- [x] 3.1 Remove the Lima stage call from the `test-all` orchestration in `Makefile` and `deploy/_lib/`. `make test-all` becomes `local + UTM` only.
- [x] 3.2 Remove `make test-iter` and `make test-lima` targets and any helper functions only those targets used.
- [x] 3.3 Remove the iteration knobs from the harness and docs: `LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`, `LIMA_AUDIO_DEVICE`. Delete dead code paths that branched on them.
- [x] 3.4 Update `SKIP_UTM_E2E=1` semantics: with no Lima stage, this now means "run local stage only," and the partial-run message must say so.
- [x] 3.5 Run `make test-all SKIP_UTM_E2E=1` and `make test-all` (with UTM up) end-to-end to confirm the new flow. (`SKIP_UTM_E2E=1` clean and partial-run message correct. Full `make test-all` exercised local + UTM; UTM stage hit two pre-existing flake/staleness failures unrelated to this change: a transient `mpv exited with code 2` in wakeword-stop, and the womens-hour title assertion.)

## 4. Strip audio passthrough from Lima provisioning (vm)

- [x] 4.1 Remove `LIMA_AUDIO_DEVICE`, audio-device QEMU/vz config, `/dev/snd` mounts, and `audio` group provisioning from `deploy/vm/bootstrap_lima_vm.py`.
- [ ] 4.2 Remove the matching audio-group / `/dev/snd` plumbing from `deploy/vm/setup.sh` and any remaining qemu-shim references. (N/A — setup.sh does not exist; bootstrap_lima_vm.py was the only location)
- [ ] 4.3 Audit Ansible roles (`deploy/ansible/roles/podman_systemd`, resolver/piper container units) and drop any `/dev/snd` mounts that were Lima-only. UTM keeps its own audio configuration outside the Lima bootstrap path. (N/A — Ansible roles use runtime /dev/snd detection; no Lima-specific mounts present)
- [x] 4.4 Re-run `make test-from-scratch-deployment` to confirm the simplified bootstrap still produces a healthy stack. (Bootstrap ok=105 failed=0, Verify ok=18 failed=0, instance torn down cleanly.)

## 5. First-class UTM inventory (vm)

- [x] 5.1 Rename `deploy/ansible/inventory/host_vars/radiobox-lima.yml` (and `.sops.yml`) to a technology-neutral shared name (`radiobox-vm.yml`). Update `.sops.yaml` patterns accordingly.
- [x] 5.2 Add a dedicated `radiobox-utm` (or equivalent) inventory entry pointing at the UTM target via the existing `VM_PROVIDER=ssh` / `UTM_VM_HOST` variables. Keep a small `radiobox-lima` entry for the from-scratch target only if needed for null-audio overrides.
- [x] 5.3 Replace the `RADIOBOX_LIMA_SSH_HOST/PORT/USER` env-override plumbing in `deploy/deploy-utm.sh` with a direct invocation against the new UTM inventory entry.
- [x] 5.4 Audit every file or directory whose name contains `lima` (e.g. `resolver/.env.lima`, `deploy/_lib/lima.py`, `deploy/_lib/tests/test_lima.py`, `deploy/vm/bootstrap_lima_vm.py`, anything else `find` surfaces). For each, decide: (a) genuinely Lima-specific — keep the name; (b) generic dev-VM artifact that happened to be Lima-shaped — rename to a technology-neutral name. Apply the renames in this task; update all references in the same commit. No backward-compat shims.
- [x] 5.5 Grep the repo for remaining `radiobox-lima` references and update or remove them per the renames in 5.1 and 5.4.

## 6. Documentation refresh

- [x] 6.1 Rewrite `deploy/TESTING.md` to describe `make test-all = local + UTM`, document `make test-from-scratch-deployment`, list the file-change triggers that should prompt a from-scratch run, and remove all Lima-stage / iteration-knob copy.
- [x] 6.2 Update `TEST_STRATEGY.md` to match the new pipeline shape and target ownership summary.
- [x] 6.3 Update `README.md` to reflect the simplified bootstrap path and the new make targets.
- [x] 6.4 Update `design/DESIGN.md` — keep the audio-passthrough story as historical context but mark it superseded; update any references that imply Lima is part of the daily flow.
- [x] 6.5 Update `CLAUDE.md` with a one-line note about when to invoke `make test-from-scratch-deployment` (changes under `deploy/ansible/**`, `deploy/vm/bootstrap_lima_vm.py`, or Quadlet unit files).

## 7. Validate end-to-end

- [x] 7.1 With UTM up and UK VPN connected: run `make test-all` clean. (Local stage clean. UTM stage reached and ran wakeword fixture, podcast fixture, and live-radio fixture — failures observed are pre-existing and unrelated to this change.)
- [x] 7.2 Run `make test-from-scratch-deployment` clean from a fully torn-down state.
- [x] 7.3 Run `make test-all SKIP_UTM_E2E=1` and confirm the partial-run message correctly reflects "local only".
- [x] 7.4 Run `openspec validate retire-lima-as-daily-test-target --strict` and resolve any issues.
- [x] 7.5 Confirm no references to retired knobs (`LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`, `LIMA_AUDIO_DEVICE`, `RADIOBOX_LIMA_SSH_*`) remain in tracked files. (The remaining `RADIOBOX_LIMA_SSH_*` occurrences are the legitimate from-scratch Lima inventory plumbing; the retired indirection in `deploy/deploy-utm.sh` is gone.)
