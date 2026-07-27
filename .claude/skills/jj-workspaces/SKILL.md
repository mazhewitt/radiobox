---
name: jj-workspaces
description: Run parallel Claude Code sessions with jj (Jujutsu) workspaces instead of git worktrees. Use when the user wants to start a second/parallel session, asks about jj, workspaces, or "worktree-free" parallel work, or when isolating concurrent work on this repo. jj is colocated (.jj next to .git) — all git tooling (Ansible, make test-*, graphify, Claude Code) keeps working.
---

# jj workspaces — parallel sessions without git worktrees

The **primary** checkout is colocated: `.jj/` sits next to `.git/`, so every
`git`-based tool (`make test-*`, `graphify update`, Claude Code itself) sees a normal
git repo there. jj just gives a lighter model for running **parallel sessions**.

Note the asymmetry: only the primary checkout is colocated. A `jj workspace add`
checkout has `.jj` and **no `.git`**, so anything shelling out to `git` from a
secondary workspace fails with `fatal: not a git repository`. Deploys used to be in
that category; `deploy/_lib/source_rev.py` now resolves image-tag revisions from
whichever VCS the checkout has, so `make deploy-*` / `update-pi` work from a workspace
(that is what makes CLAUDE.md's clean-workspace hotfix procedure viable). If you add a
new `git` shell-out under `deploy/`, make it go through that helper or it will
reintroduce the same breakage.

The mental shift: in jj the working copy is **always already a commit** (`@`, an
anonymous change). Nothing is "uncommitted floating on main." Each parallel session
gets its own **workspace** (jj's worktree equivalent) with its own `@`, so sessions
can't clobber each other's WIP.

## Start a new parallel session

From a **new terminal** — create an isolated workspace off clean `main`, then run the
session there:

```bash
jj workspace add --revision main ~/radiobox-B
cd ~/radiobox-B && claude
```

That workspace shares this repo's full history but has its own working copy. The
original session is untouched. Use a descriptive path per task (`~/radiobox-<task>`).

## Inspect / navigate

```bash
jj log --limit 5        # @ (your WIP) + main; other workspaces show as <name>@
jj status               # what's changed in this workspace's working copy
jj workspace list       # all workspaces
jj op log --limit 5     # global operation log across ALL workspaces
```

## Everyday moves

- **Name your WIP** (avoids "no description set"): `jj describe -m "…"`
- **Start a fresh change** without stashing (often removes the need for a 2nd workspace):
  `jj new main`
- **Undo anything, from any workspace**: `jj undo` (reverses the last operation;
  `jj op restore <id>` to go further back). This is the cross-session safety net
  worktrees don't have.
- **Publish a change** (only when you actually want a branch on origin):
  ```bash
  jj bookmark create <name> -r @
  jj git push --bookmark <name>
  ```
  No branch name is needed for throwaway agent runs — that's the win over
  `git worktree add -b <branch>`, which litters origin with `claude/*` branches.
- **Pull / sync**: `jj git fetch` then rebase onto `trunk()` (aliased to `main@origin`).

## Tear down

```bash
rm -rf ~/radiobox-B && jj workspace forget radiobox-B
```

Back out of jj entirely (zero history loss — plain git returns exactly as it was):

```bash
rm -rf .jj
```

## Gotcha: two flavours of isolation coexist

Claude Code's Agent tool `isolation: "worktree"` shells out to **`git worktree add`**,
not jj. In this colocated repo those still work (commits land in the shared git backend
and jj imports them on the next snapshot), but jj treats them as foreign submodules —
you'll see `ignoring git submodule at ".claude/worktrees/…"` and they will **not** appear
in `jj workspace list`. So: **jj workspaces** for sessions you start by hand,
**git worktrees** for ones the Agent tool spawns automatically. Not broken, just
two-worlds — don't expect `jj` to manage the Agent-tool worktrees.

## One-time setup (already done; here for reference / re-bootstrap)

```bash
brew install jj
jj config set --user user.name  "mazhewitt"
jj config set --user user.email "mazda@aduki.co.uk"
jj git init --colocate                    # in the repo root
jj bookmark track main --remote=origin
```
