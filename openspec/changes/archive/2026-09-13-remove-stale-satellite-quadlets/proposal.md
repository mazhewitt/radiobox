## Why

`deploy/satellite/quadlets/` holds six `.container` files that nothing reads.
Ansible renders the deployed units from
`deploy/ansible/roles/quadlet_install/templates/*.container.j2`, and
`design/DESIGN.md:289` records that the templates became canonical at Slice 5.
The stale copies were never removed, and every one of them still opens with:

```
# Source of truth: deploy/satellite/quadlets/<name>.container
```

So the repo actively instructs the next reader to edit a file that ships
nothing. This is not hypothetical — it is a recorded landmine in `CLAUDE.md`
("edit `quadlet_install/templates/*.j2`, not `deploy/satellite/quadlets`") and
in the agent memory, meaning it has already cost debugging time at least once.

The drift is now large enough that the stale copies are actively misleading
rather than merely redundant. `radiobox-wakeword.container` is missing the whole
PipeWire cutover, the wake-clips spool mount and the self-healing watchdog
block, and still carries dead `__WAKEWORD_IMAGE_TAG__` sed placeholders from a
pre-Ansible deploy mechanism.

Two *normative* specs also name the doomed path, which is why this is a change
rather than a doc fix:

- `openspec/specs/resolver-packaging/spec.md:216` — a `SHALL` requirement naming
  `deploy/satellite/quadlets/radiobox-resolver.container` as the file that must
  declare `AddDevice=/dev/snd`.
- `openspec/specs/container-self-healing/spec.md:152` — requires the
  restart-storm knobs be declared "in both the
  `deploy/satellite/quadlets/*.container` source-of-truth and its corresponding
  `quadlet_install` `*.container.j2` template". Deleting the directory makes
  this requirement literally unsatisfiable as written.

`deploy/satellite/README.md:84` contradicts itself inside three sentences,
claiming the directory "remains the behavioral source of truth" and then that
Ansible renders the units from the Jinja2 templates.

Found by the 2026-08-30 architecture-debt survey, item 1 of
`.scratch/architecture-debt-survey/02-free-deletions-and-stale-truth.md`
(triaged 2026-08-31).

## What Changes

- Delete `deploy/satellite/quadlets/` (6 `.container` files).
- Repoint both normative spec references at
  `deploy/ansible/roles/quadlet_install/templates/`, and drop the
  container-self-healing requirement's now-impossible dual-source clause.
- Rewrite the self-contradicting `deploy/satellite/README.md` §Quadlets
  paragraph so it names the templates as canonical and drops the 6-item list of
  deleted files.
- Add a tripwire to `make test-local` that fails if a second Quadlet source tree
  reappears outside `quadlet_install/templates/` — the same guard pattern the
  session-artifact tripwire established in `remove-committed-bbc-profile`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `resolver-packaging`: the `/dev/snd` passthrough requirement names the Jinja2
  template as the file that must declare `AddDevice=/dev/snd`. The deployed-unit
  scenarios are unchanged — they already assert against
  `/etc/containers/systemd/radiobox-resolver.container`, i.e. the rendered
  output, not the source.
- `container-self-healing`: the restart-storm guard requirement drops the
  "in both … source-of-truth and its corresponding template" clause and names a
  single canonical source. The deploy-time `StartLimitIntervalUSec` assertion —
  the part that actually enforces the guarantee — is unchanged.

Both edits are *path corrections and a source-count reduction*. No deployed
behaviour changes: the units on disk on the Pi and the VM are byte-identical
before and after, because they were always rendered from the templates.

## Impact

- Deployment targets: **none at runtime.** Nothing in `update.yml`, any role, or
  the Makefile reads the deleted directory. Per `CLAUDE.md`'s testing rule this
  is not a structural bootstrap change — no Quadlet unit is added, removed or
  renamed, so `make test-from-scratch-deployment` is not required. `make test-all`
  is the gate.
- Repo: `deploy/satellite/quadlets/` (deleted), `deploy/satellite/README.md`,
  two files under `openspec/specs/` (via this change's deltas), one new guard
  script wired into `make test-local`.
- Content tiers: unaffected (T1/T2/T3 untouched).
- Phase: maintenance/hardening of the Phase-2+ satellite deploy stack; no
  roadmap feature work.

## Risk

Low, with one thing to check rather than assume: the stale copies must not be
the *only* home of any directive. The templates drifted ahead, not behind, but
"ahead" was never verified directive-by-directive. Task 1.1 diffs each stale
file against its template and records any directive present only in the stale
copy before anything is deleted. If one exists, it is a real bug in the deployed
unit and gets its own task — not a reason to keep the directory.
