# Handoff — ship the wake verifier to the Pi (05), laptop leg

**For:** the Claude Code session on the MacBook, where the Fusion VM `radiobox-vm` lives.
**From:** the Mac Studio session, 2026-10-01.

## State

- Issue: [05-ship-verifier-enforce.md](05-ship-verifier-enforce.md). Its status line and its
  `## Comments` → "2026-10-01 — implemented; Pi deploy not run" are the full record of what was
  built and tested. Read them; nothing is repeated here.
- Code: branch **`wake-verifier-ship`** on origin. It is one commit on top of `main` d83d1e0c,
  "feat(satellite): ship the wake verifier — enforce from day one (05)", and includes this file.
  It is not merged, and `main` is untouched.
- `make test-local` is green on the Studio except a known harness gap (see "Gotchas"). The
  satellite suite is 410 passed. The `deploy/_lib` suite is 308 OK.

## What is left (in order)

1. **Clean workspace off the branch.** Don't use the primary checkout if it carries WIP; prod
   deploys ship the working tree.
   ```
   cd ~/projects/radiobox && jj git fetch
   jj workspace add --revision wake-verifier-ship ~/radiobox-verifier-ship
   cd ~/radiobox-verifier-ship
   ```
2. **`make test-from-scratch-deployment`.** This is `deploy-vm` + `test-all`. It is owed because
   the wakeword quadlet gained `Volume=/var/lib/radiobox/models:/var/lib/radiobox/models:ro`
   (CLAUDE.md, 05 §4).
   - On the VM the verifier is **off** (`wake_verifier_path: ""` in `group_vars/all.yml`).
     The VM leg therefore checks the structural change: the dir is created before the unit
     starts, the mount works, and the env renders. Wake behaviour should not change.
   - If wakeword crash-loops with `statfs … /var/lib/radiobox/models`, the `env_rendering` dir
     task did not run before `quadlet_install`.
3. **`make update-pi`** from the same workspace, only once step 2 is green:
   `caffeinate -i make update-pi`. Per memory `prod-deploy-denied-in-auto-mode`, Maz may need to
   run it himself with a `!` prefix. Then run `make verify-pi`. Two new read-only checks should
   pass: the weights exist at `/var/lib/radiobox/models/verifier-hey_jarvis.npz`, and
   `wakeword.env` names them.
4. **Post-deploy smoke.**
   - The wakeword journal should log `wake verifier loaded from /var/lib/radiobox/models/verifier-hey_jarvis.npz`.
     A `wake verifier disabled: cannot load …` WARN means it is silently off.
   - A real "hey jarvis" should give `attrs.verifier_score` on `wake.capture`.
   - TV-speech fires should produce `wake.verifier_rejected` spans in Loki.
   - Use the `analyse-logs` skill.
5. **Land it.** Once deployed and sane, move `main` to the commit (how is Maz's call). Set 05 to
   done with a dated comment. 05's "After deploy" section lists what "ok" looks like and the
   rollback knobs (`wake_verifier_mode: shadow` or `wake_verifier_path: ""`).

## Gotchas found on the Studio

- **Size-gate self-test fails in any jj secondary workspace.** The failing assertion is
  `scripts/tests/test_check_source_file_size.sh` §15: it recomputes its expected count with
  `git ls-files`, which yields 0 when there is no `.git`.
  - Expect `test-local`, and therefore `test-all`, to stop there when run from the workspace. The
    local stage aborts before the VM stage, so **step 2 will not reach the VM** until this is
    dealt with.
  - Options: fix the test to fall back to `jj file list` (the gate script already supports jj,
    so this is small; do it with TDD as its own commit), or run step 2 from a colocated git
    checkout of `wake-verifier-ship`.
  - The gate itself passes, with 295 files checked.
- `test-all.sh` calls `python3`. Non-interactively that may be Xcode's 3.9, and two
  `deploy/_lib` tests need 3.10+. Put a 3.12 `python3` first on PATH if you hit
  `TypeError: unsupported operand type(s) for |`.
- A fresh workspace needs `cd resolver && npm ci` before `test-local`.

## Suggested skills

`jj-workspaces` (workspace setup and teardown), `tdd` (size-gate harness fix), `analyse-logs`
(post-deploy span checks).
