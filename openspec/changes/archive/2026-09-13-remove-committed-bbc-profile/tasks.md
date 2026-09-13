## 1. Tip fix — untrack and ignore (repo, agent-safe)

- [x] 1.1 Add `.gitignore` entries: `resolver/.bbc-profile/`,
      `resolver/test_output*.log` (confirm `bbc-storage-state*.json` and
      `*.ovpn` remain covered)
- [x] 1.2 `git rm -r --cached resolver/.bbc-profile` and
      `git rm --cached resolver/test_output*.log`; verify
      `git ls-files resolver/.bbc-profile | wc -l` is 0 and the working-tree
      copies still exist locally
- [x] 1.3 Move `@playwright/test` from `dependencies` to `devDependencies` in
      `resolver/package.json` (imported nowhere in src/ or tests/); run the
      resolver offline test suite
- [x] 1.4 Fix `resolver/scripts/capture-bbc-radio1.mjs`: delete it if
      confirmed unreferenced, else point `userDataDir` at an ignored path and
      remove the stale `/Users/mazdahewitt/...` reference

## 2. Guard — session-artifact tripwire (repo, TDD)

- [x] 2.1 Write a failing test for `scripts/check_no_session_artifacts.sh`
      (mirror the size-tripwire test approach): a fixture tracked-file list
      containing `Default/Cookies` must fail; a clean list must pass
- [x] 2.2 Implement the script over `git ls-files` with the pattern list from
      design decision 3; make the test pass
- [x] 2.3 Wire it into `make test-local`; run `make test-local` green
      (task 1.2 must land first or the guard fires on the profile itself)

## 3. Session invalidation (vm + prod, human-in-the-loop for credentials)

- [x] 3.1 Rotate the BBC ID password (human); update `resolver.env` on VM and
      prod hosts via the Ansible env flow — vm, mac-studio
      (done 2026-08-31 — sops edit both group_vars, deploy-vm + update-pi re-rendered both hosts)
- [x] 3.2 Re-authenticate the resolver (fresh `bbc-storage-state.json`) on the
      VM; verify `/health` reports `session.authenticated: true` — vm
      (done 2026-08-31 13:01 — login ok, health authenticated, storage state rewritten)
- [x] 3.3 Repeat re-auth + `/health` verification on prod — satellite/vm prod
      stack (done 2026-08-31 14:29 — Pi resolver login ok, health authenticated,
      storage state rewritten)
- [x] 3.4 `make test-all` to confirm no playback regression (2026-09-13: `make test-local` exit 0 — 1404 Rust tests + resolver/satellite/deploy-lib suites + all tripwires green; VM leg `make test-vm` exit 0 after one re-run — first run failed in `episode-topic-e2e` leg (c) on a timing collision now filed as `.scratch/list-turn-outlives-listen-watchdog/01`, and a leftover fixture-mode `wakeword.env` filed as `.scratch/vm-test-suite-gaps/02`; neither relates to this change)

## 4. History purge (human-run checklist — do NOT run from an agent loop)

- [x] 4.1 Prepare: stop other sessions/workspaces; create a backup bundle
      (`git bundle create ../radiobox-pre-purge.bundle --all`)
      (done 2026-08-31 — bundle at `~/radiobox-pre-purge.bundle`, 70M; wake-vad
      workspace WIP saved to `~/radiobox-wake-vad-wip.patch` first)
- [x] 4.2 Run `git filter-repo --invert-paths --path resolver/.bbc-profile
      --path-glob 'resolver/test_output*.log'`; force-push; verify blobs gone
      (`git rev-list --objects --all | grep bbc-profile` empty, repo size down)
      (done 2026-08-31 — all branches + tags force-pushed; .git 89M→37M; only
      remaining path matches are this change's own docs and 5 innocuous
      historical `vm-service/test_output*.log` vitest logs, secret-scanned
      clean and left in place as out of the recorded scope)
- [x] 4.3 Re-sync jj (`jj git import`; re-clone + re-add workspaces if
      wedged); re-sync VM/cloud checkouts
      (done 2026-08-31 — jj wedged as anticipated; recovered by dropping stale
      `refs/jj/*`, reflog expire + gc, `rm -rf .jj` + `jj git init --colocate`.
      jj op history lost (accepted recovery path); wake-vad workspace must be
      re-added, its WIP is in the patch above. VM has no repo clone
      (`/opt/radiobox` is deployed fixtures only) — nothing to re-sync)
- [x] ~~4.4 Alternatively, record an explicit accept-exposure decision in
      design.md Open Questions and mark 4.1–4.3 not applicable~~ — n/a, the
      purge (4.1–4.3) was run

## 5. Close out

- [x] 5.1 Remove
      `.scratch/architecture-debt-survey/01-committed-bbc-profile-and-stale-artifacts.md`
      and note the promotion in `.scratch/architecture-debt-survey/SURVEY.md`
      (already done 2026-08-31 — the file is gone and SURVEY.md's 01 line records the
      promotion, tip fix, rotation and purge; ticked 2026-09-13)

---

**Status note (2026-08-30, scratch-loop iteration 1):** groups 1–2 landed and
gated green; groups 3–4 are ready-for-human and NOT started — the leaked BBC
session material remains valid until task 3.1–3.2 (password rotation +
re-auth) run. Group 5 waits on 3–4 (or an explicit accept-exposure decision
recorded in design.md Open Questions).

**Status note (2026-08-31):** groups 3–4 done (human-directed): password
rotated, both hosts re-rendered + re-authenticated (`session.authenticated:
true` on VM and Pi), history purged and force-pushed. Outstanding: 3.4
`make test-all` regression pass, re-add the wake-vad jj workspace, and delete
`~/radiobox-pre-purge.bundle` after final verification — **the bundle itself
still contains the leaked profile**.
