# Triage Labels

The skills speak in terms of five canonical triage roles. This file maps those roles to the actual strings used in Radiobox's tracker. Because issues live as markdown files under `.scratch/<slug>/`, the labels are recorded as a `Status:` line near the top of each file rather than as GitHub labels.

| Canonical role     | String used in `Status:` line | Meaning                                  |
| ------------------ | ----------------------------- | ---------------------------------------- |
| `needs-triage`     | `needs-triage`                | Maintainer needs to evaluate this issue  |
| `needs-info`       | `needs-info`                  | Waiting on reporter for more information |
| `ready-for-agent`  | `ready-for-agent`             | Fully specified, ready for an AFK agent  |
| `ready-for-human`  | `ready-for-human`             | Requires human implementation            |
| `wontfix`          | `wontfix`                     | Will not be actioned                     |

Example header in a `.scratch/<slug>/01-foo.md` file:

```markdown
# Foo: bar is broken

Status: needs-triage
Reported: 2026-05-11
Reporter: mazda

## Description
…
```

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), update the `Status:` line to the corresponding string.

## Promotion out of triage

When an item leaves `.scratch/` and becomes an OpenSpec change (see `issue-tracker.md`), the `Status:` line stops being meaningful — OpenSpec has its own lifecycle (proposed, in-progress, archived) that takes over. Don't carry the triage label into the `proposal.md`.
