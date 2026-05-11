# Issue tracker: Local Markdown + OpenSpec (two-tier)

Radiobox uses a two-tier workflow:

- **`.scratch/<feature-slug>/`** — informal incoming work: bug reports, half-formed ideas, drive-by feature requests. This is where `triage` lives.
- **`openspec/changes/<name>/`** — formal work: anything promoted out of triage into a real change with proposal, design, deltas, and tasks.

The two layers are not parallel trackers; `.scratch/` is the funnel, OpenSpec is the formal layer downstream. An item in `.scratch/` is *either* still being triaged, or has been promoted (and the `.scratch/` directory can then be deleted).

## `.scratch/` conventions

- One issue or feature per directory: `.scratch/<slug>/`
- Issue files: `.scratch/<slug>/<NN>-<short-name>.md`, numbered from `01`
- Optional draft PRD: `.scratch/<slug>/PRD.md` (lightweight — full PRDs become `openspec/changes/<name>/proposal.md` on promotion)
- Triage state is recorded as a `Status:` line near the top of each file (see `triage-labels.md` for the role strings)
- Comments and conversation history append to the bottom under a `## Comments` heading

## Promotion: `.scratch/` → `openspec/changes/`

When triage decides an item is `ready-for-agent` or `ready-for-human`, it gets promoted:

1. Run the relevant OpenSpec skill (`openspec-new-change`, `openspec-propose`, or `openspec-ff`) to generate the change directory under `openspec/changes/<name>/`
2. Carry over the relevant content from the `.scratch/` file(s) into the new `proposal.md`
3. Delete the `.scratch/<slug>/` directory (or move it to `.scratch/archive/` if there's history worth keeping)

Items marked `wontfix` are deleted from `.scratch/` with a one-line note in the relevant commit message.

## When a skill says "publish to the issue tracker"

Create a new file under `.scratch/<slug>/`, creating the directory if needed. Do **not** create an OpenSpec change directly — that's a promotion decision, not a triage decision.

## When a skill says "fetch the relevant ticket"

The user will normally pass a path or slug. If they reference an `openspec/changes/<name>/` directory, read that. If they reference a `.scratch/<slug>/` directory, read those files.

## When a skill says "verify against the spec"

Use `openspec-verify-change` for OpenSpec changes. `.scratch/` items don't have a verification step — they're informal until promoted.
