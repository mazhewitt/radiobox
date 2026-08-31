## 1. Delete the stale tree (repo, agent-safe)

- [ ] 1.1 Re-run the design Decision 2 gate before deleting anything: for each
      `deploy/satellite/quadlets/*.container`, diff its full `Key=Value` lines
      against `deploy/ansible/roles/quadlet_install/templates/<name>.j2` and
      confirm every stale-only line is still accounted for by the table in
      `design.md`. Expected result: only the dead `__*_IMAGE_TAG__` `Image=`
      placeholders, the variabilised gluetun openvpn `Volume=`, the
      `PodmanArgs=--replace` subset, the wakeword fixtures `Volume=`, and the
      `After=`/`Wants=` supersets. **A stale-only directive that is NOT in that
      table is a real bug in the deployed unit — stop, port it to the template
      as its own task, and re-run this gate.**
- [ ] 1.2 `git rm -r deploy/satellite/quadlets`; verify
      `git ls-files deploy/satellite/quadlets | wc -l` is 0
- [ ] 1.3 Rewrite the `deploy/satellite/README.md` §Quadlets paragraph
      (currently line ~84): name
      `deploy/ansible/roles/quadlet_install/templates/*.container.j2` as the
      canonical source, delete the self-contradicting "remain the behavioral
      source of truth" sentence and the 6-item list of removed files. Grep the
      rest of the file for other references to the deleted path.

## 2. Spec corrections (deltas in this change; do NOT edit `openspec/specs/` directly)

- [ ] 2.1 `specs/resolver-packaging/spec.md` — `/dev/snd` requirement names the
      `.j2` template instead of the deleted unit; three scenarios unchanged
      (they already assert against the rendered
      `/etc/containers/systemd/radiobox-resolver.container`). *Delta already
      drafted — review, don't rewrite.*
- [ ] 2.2 `specs/container-self-healing/spec.md` — restart-storm requirement
      drops the "in both … source-of-truth and its corresponding template"
      clause, names a single canonical source, and gains the
      second-source-tree scenario that the task-3 tripwire implements. *Delta
      already drafted — review, don't rewrite.*
- [ ] 2.3 Confirm no other `openspec/specs/` file references
      `deploy/satellite/quadlets` (`grep -rn "satellite/quadlets" openspec/specs/`
      must be empty after sync). Archived changes under
      `openspec/changes/archive/` are history — leave them alone.

## 3. Tripwire — one Quadlet source tree (repo, TDD)

Mirrors `scripts/check_no_session_artifacts.sh` and its test, per design
Decision 4. Group is independently droppable if it proves noisy.

- [ ] 3.1 Write the failing test first:
      `scripts/tests/test_check_single_quadlet_source.sh`, same shape as
      `scripts/tests/test_check_no_session_artifacts.sh` — a fixture
      tracked-file list containing `deploy/satellite/quadlets/foo.container`
      must FAIL; a list containing only
      `deploy/ansible/roles/quadlet_install/templates/*.j2` must PASS. Watch it
      go red before writing the script.
- [ ] 3.2 Implement `scripts/check_single_quadlet_source.sh` over `git ls-files`:
      fail on any tracked `*.container`, `*.volume` or `*.network` (with or
      without a `.j2` suffix) whose path is not under
      `deploy/ansible/roles/quadlet_install/templates/`. Path-text matching
      only — open nothing. Name the offending path and state that
      `quadlet_install/templates/` is the only Quadlet source. No env-var
      escape hatch; accepting a new location is a reviewed one-line edit.
      Verified 2026-08-31: the only tracked files outside the template dir are
      the six this change deletes, so the guard is clean once task 1.2 lands.
- [ ] 3.3 Wire both into the local leg of `deploy/test-all.sh` beside the
      existing tripwires (lines ~140–152). **Task 1.2 must land first** or the
      guard fires on the files it is meant to prevent.

## 4. Verify

- [ ] 4.1 `make test-local` green (redirect to a file and check `$?` — never
      pipe a gate command)
- [ ] 4.2 `make test-all` green — the VM leg is what proves the deletion did not
      disturb the deploy. PREFLIGHT: `ssh radiobox-vm` reachable, dev ASR
      listening (`lsof -i :8645`, else `make asr-server-dev`), laptop Ollama up
      (`curl -s :11434/api/version`).
- [ ] 4.3 `make test-from-scratch-deployment` is **NOT** required: per
      `CLAUDE.md` it is for structural bootstrap changes to `update.yml`, and no
      Quadlet `.container`/`.network`/`.volume` unit is added, removed or
      renamed here — only an unread duplicate source file is deleted. Record
      this reasoning rather than silently skipping it.
- [ ] 4.4 `graphify update .`

## 5. Close out

- [ ] 5.1 Update
      `.scratch/architecture-debt-survey/02-free-deletions-and-stale-truth.md`:
      mark Unit B (item 1) promoted to this change. Note the promotion in
      `.scratch/architecture-debt-survey/SURVEY.md`. Keep the file — its Unit A
      items are still queued for the scratch loop, so this directory is not
      deleted at promotion (contra the usual `issue-tracker.md` rule).
