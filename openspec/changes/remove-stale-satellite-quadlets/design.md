# Design — remove the stale satellite Quadlet source tree

## Context

Two Quadlet source trees exist. Only one is read:

| Tree | Files | Read by | Status |
| --- | --- | --- | --- |
| `deploy/ansible/roles/quadlet_install/templates/*.j2` | 24 | the `quadlet_install` Ansible role, every deploy | canonical since Slice 5 |
| `deploy/satellite/quadlets/*.container` | 6 | nothing | stale since Slice 5 |

The stale tree is not inert: each file's first line asserts that it is the
source of truth, so a reader who finds it by grep and edits it ships nothing and
gets no error. `DESIGN.md:289` already records the correct answer; the stale
files, `deploy/satellite/README.md`, and two spec requirements do not.

## Decision 1 — delete rather than tombstone

Options considered:

1. **Delete the directory.** One source tree, no ambiguity.
2. Keep the directory with the headers rewritten to point at the templates.
3. Replace it with a single `README` tombstone naming the templates.

Chose (1). The point of the change is to remove a second place to look; (2) and
(3) both preserve a path that grep still finds and that a future reader must
still reason about. `DESIGN.md:289` already carries the "was
`deploy/satellite/quadlets/` pre-Slice 5" history, so the provenance is not
lost, and git history holds the files if they are ever wanted.

## Decision 2 — nothing lives only in the stale copies (verified 2026-08-31)

The one real risk in deleting a config tree is that a directive survives only
there, making the deployed unit quietly wrong. Checked directly rather than
assumed, comparing full `Key=Value` lines in each stale file against its
template. Every stale-only line resolves to a template line:

| Stale-only line | Template |
| --- | --- |
| `Image=localhost/radiobox-*:__*_IMAGE_TAG__` (all 6) | dead sed placeholders from the pre-Ansible deploy; templates set the image via Jinja |
| gluetun `Volume=/etc/radiobox/openvpn:/gluetun/openvpn:ro,Z` | line 40, `{{ radiobox_env_dir }}/openvpn:/gluetun/openvpn:ro,Z` — same mount, variabilised |
| orchestrator `PodmanArgs=--replace` | line 48, `PodmanArgs=--replace --ipc=host` — superset |
| wakeword `Volume=/opt/radiobox/fixtures:/opt/radiobox/fixtures:ro` | line 36, `{{ fixture_dir }}:{{ fixture_dir }}:ro` |
| piper / resolver / wakeword `After=` and `Wants=` | templates carry the same units plus a conditional `radiobox-pipewire.service` — superset |

At the directive-name level the templates are a strict superset for all six
files. **No stale-only directive exists**, so the deletion cannot regress a
deployed unit, and the drift is entirely in the other direction: the templates
carry the PipeWire cutover, the wake-clips spool mount and the self-healing
watchdog block that the stale copies never received.

This is the empirical check the deletion hinged on; task 1.1 re-runs it as a
gate rather than trusting this record, since the trees can drift again between
now and implementation.

## Decision 3 — the spec edits are path corrections, not behaviour changes

Both requirements keep their force; only the file they name changes.

`resolver-packaging` — "Resolver Quadlet exposes /dev/snd" names the stale
resolver unit as the file that must declare `AddDevice=/dev/snd`. Its three
scenarios all assert against the *deployed* unit
(`/etc/containers/systemd/radiobox-resolver.container`) and `podman inspect`,
so they are untouched: they were always testing the rendered output.

`container-self-healing` — "Restart-storm guard knobs are honoured from the
`[Unit]` section" requires the knobs in "both the
`deploy/satellite/quadlets/*.container` source-of-truth and its corresponding
`quadlet_install` `*.container.j2` template". Deleting the directory makes this
unsatisfiable as written, so the dual-source clause goes and a single canonical
source is named. The enforcement that actually matters — the deploy-time
`systemctl show <unit> -p StartLimitIntervalUSec` assertion — is unchanged, and
it, not the source-file wording, is what keeps the guarantee honest.

## Decision 4 — add a tripwire, following the established pattern

A one-line `# Source of truth:` header was enough to mislead for three slices,
and the same class of mistake has now been recorded twice (this issue, and the
`quadlet-source-of-truth-landmine` note in `CLAUDE.md`). Deleting the files
fixes today's instance without preventing the next one — a future slice can
re-introduce a "convenient local copy" and the repo will not object.

`remove-committed-bbc-profile` established the pattern for exactly this
situation: a cheap `make test-local` guard that fails when a known bad shape
reappears. Mirror it — fail if any `*.container`, `*.volume` or `*.network` file
is tracked outside `deploy/ansible/roles/quadlet_install/templates/`.

Kept as its own task group so it can be dropped without blocking the deletion if
it proves noisier than it is worth.

## Non-goals

- Reconciling template drift. The templates are canonical and correct; nothing
  here changes what is deployed.
- Touching `sounds/`, the `airplay` sidecar quadlets, or any other item from the
  architecture-debt survey. Unit A of survey issue 02 (the pure code deletions)
  ships separately via the scratch loop.

## Open questions

None. The one open risk (Decision 2) was closed by direct comparison before the
change was written.
