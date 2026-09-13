## 1. Delete the stale tree (repo, agent-safe)

- [x] 1.1 Re-run the design Decision 2 gate before deleting anything: for each
      `deploy/satellite/quadlets/*.container`, diff its full `Key=Value` lines
      against `deploy/ansible/roles/quadlet_install/templates/<name>.j2` and
      confirm every stale-only line is still accounted for by the table in
      `design.md`. Expected result: only the dead `__*_IMAGE_TAG__` `Image=`
      placeholders, the variabilised gluetun openvpn `Volume=`, the
      `PodmanArgs=--replace` subset, the wakeword fixtures `Volume=`, and the
      `After=`/`Wants=` supersets. **A stale-only directive that is NOT in that
      table is a real bug in the deployed unit — stop, port it to the template
      as its own task, and re-run this gate.**
      **Re-run 2026-09-13, PASSED.** Full `Key=Value` diff per file, stale-only lines:
      chromium: `Image=…__CHROMIUM_IMAGE_TAG__`; gluetun: `Image=…`, the openvpn `Volume=`
      (variabilised in the template); orchestrator: `Image=…`, `PodmanArgs=--replace`
      (template: `--replace --ipc=host`); piper: `Image=…`, `After=`/`Wants=network-online.target`
      (template superset); resolver: `Image=…`, `After=`/`Wants=radiobox-gluetun.service`
      (superset); wakeword: `Image=…`, fixtures `Volume=` (variabilised), `After=`/`Wants=`
      (superset). No directive NAME exists in any stale file that is absent from its template.
      Exactly the design table — nothing new.
- [x] 1.2 (done 2026-09-13, 0 tracked files remain) `git rm -r deploy/satellite/quadlets`; verify
      `git ls-files deploy/satellite/quadlets | wc -l` is 0
- [x] 1.3 (done 2026-09-13; no other reference in the file) Rewrite the `deploy/satellite/README.md` §Quadlets paragraph
      (currently line ~84): name
      `deploy/ansible/roles/quadlet_install/templates/*.container.j2` as the
      canonical source, delete the self-contradicting "remain the behavioral
      source of truth" sentence and the 6-item list of removed files. Grep the
      rest of the file for other references to the deleted path.

## 2. Spec corrections (deltas in this change; do NOT edit `openspec/specs/` directly)

- [x] 2.1 (reviewed 2026-09-13, unchanged) `specs/resolver-packaging/spec.md` — `/dev/snd` requirement names the
      `.j2` template instead of the deleted unit; three scenarios unchanged
      (they already assert against the rendered
      `/etc/containers/systemd/radiobox-resolver.container`). *Delta already
      drafted — review, don't rewrite.*
- [x] 2.2 (reviewed 2026-09-13, unchanged) `specs/container-self-healing/spec.md` — restart-storm requirement
      drops the "in both … source-of-truth and its corresponding template"
      clause, names a single canonical source, and gains the
      second-source-tree scenario that the task-3 tripwire implements. *Delta
      already drafted — review, don't rewrite.*
- [x] 2.3 (verified after the archive sync 2026-09-13: `grep -rn satellite/quadlets openspec/specs/` is empty) Confirm no other `openspec/specs/` file references
      `deploy/satellite/quadlets` (`grep -rn "satellite/quadlets" openspec/specs/`
      must be empty after sync). Archived changes under
      `openspec/changes/archive/` are history — leave them alone.

## 3. Tripwire — one Quadlet source tree (repo, TDD)

Mirrors `scripts/check_no_session_artifacts.sh` and its test, per design
Decision 4. Group is independently droppable if it proves noisy.

- [x] 3.1 (2026-09-13: watched red — 1 passed, 14 failed, script missing) Write the failing test first:
      `scripts/tests/test_check_single_quadlet_source.sh`, same shape as
      `scripts/tests/test_check_no_session_artifacts.sh` — a fixture
      tracked-file list containing `deploy/satellite/quadlets/foo.container`
      must FAIL; a list containing only
      `deploy/ansible/roles/quadlet_install/templates/*.j2` must PASS. Watch it
      go red before writing the script.
- [x] 3.2 (2026-09-13: 15/15 green; mutation check — a list carrying the deleted wakeword path exits 1) Implement `scripts/check_single_quadlet_source.sh` over `git ls-files`:
      fail on any tracked `*.container`, `*.volume` or `*.network` (with or
      without a `.j2` suffix) whose path is not under
      `deploy/ansible/roles/quadlet_install/templates/`. Path-text matching
      only — open nothing. Name the offending path and state that
      `quadlet_install/templates/` is the only Quadlet source. No env-var
      escape hatch; accepting a new location is a reviewed one-line edit.
      Verified 2026-08-31: the only tracked files outside the template dir are
      the six this change deletes, so the guard is clean once task 1.2 lands.
- [x] 3.3 (2026-09-13, after the session-artifact block) Wire both into the local leg of `deploy/test-all.sh` beside the
      existing tripwires (lines ~140–152). **Task 1.2 must land first** or the
      guard fires on the files it is meant to prevent.

## 4. Verify

- [x] 4.1 `make test-local` green (2026-09-13: `make test-local` exit 0 — 1404 Rust tests + resolver/satellite/deploy-lib suites + all tripwires green; VM leg `make test-vm` exit 0 after one re-run — first run failed in `episode-topic-e2e` leg (c) on a timing collision now filed as `.scratch/list-turn-outlives-listen-watchdog/01`, and a leftover fixture-mode `wakeword.env` filed as `.scratch/vm-test-suite-gaps/02`; neither relates to this change) (redirect to a file and check `$?` — never
      pipe a gate command)
- [x] 4.2 `make test-all` green (same run as 4.1) — the VM leg is what proves the deletion did not
      disturb the deploy. PREFLIGHT: `ssh radiobox-vm` reachable, dev ASR
      listening (`lsof -i :8645`, else `make asr-server-dev`), laptop Ollama up
      (`curl -s :11434/api/version`).
- [x] 4.3 (reasoning recorded, skipped 2026-09-13) `make test-from-scratch-deployment` is **NOT** required: per
      `CLAUDE.md` it is for structural bootstrap changes to `update.yml`, and no
      Quadlet `.container`/`.network`/`.volume` unit is added, removed or
      renamed here — only an unread duplicate source file is deleted. Record
      this reasoning rather than silently skipping it.

## 5. Close out

- [x] 5.1 (done 2026-09-13) Update
      `.scratch/architecture-debt-survey/02-free-deletions-and-stale-truth.md`:
      mark Unit B (item 1) promoted to this change. Note the promotion in
      `.scratch/architecture-debt-survey/SURVEY.md`. Keep the file — its Unit A
      items are still queued for the scratch loop, so this directory is not
      deleted at promotion (contra the usual `issue-tracker.md` rule).
