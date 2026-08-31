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
- [ ] 3.4 `make test-all` to confirm no playback regression

## 4. History purge (human-run checklist — do NOT run from an agent loop)

- [ ] 4.1 Prepare: stop other sessions/workspaces; create a backup bundle
      (`git bundle create ../radiobox-pre-purge.bundle --all`)
- [ ] 4.2 Run `git filter-repo --invert-paths --path resolver/.bbc-profile
      --path-glob 'resolver/test_output*.log'`; force-push; verify blobs gone
      (`git rev-list --objects --all | grep bbc-profile` empty, repo size down)
- [ ] 4.3 Re-sync jj (`jj git import`; re-clone + re-add workspaces if
      wedged); re-sync VM/cloud checkouts
- [ ] 4.4 Alternatively, record an explicit accept-exposure decision in
      design.md Open Questions and mark 4.1–4.3 not applicable

## 5. Close out

- [ ] 5.1 Remove
      `.scratch/architecture-debt-survey/01-committed-bbc-profile-and-stale-artifacts.md`
      and note the promotion in `.scratch/architecture-debt-survey/SURVEY.md`

---

**Status note (2026-08-30, scratch-loop iteration 1):** groups 1–2 landed and
gated green; groups 3–4 are ready-for-human and NOT started — the leaked BBC
session material remains valid until task 3.1–3.2 (password rotation +
re-auth) run. Group 5 waits on 3–4 (or an explicit accept-exposure decision
recorded in design.md Open Questions).
