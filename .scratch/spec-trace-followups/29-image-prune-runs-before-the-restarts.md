# The image prune runs before the services restart, and the test that guards the order cannot see it

Status: done (implemented 2026-11-24) — was: ready-for-agent (2026-11-23 — one cause, deploy-automation only, offline-verifiable)
Priority: low
Reported: 2026-11-23
Reporter: claude (test-gap lanes run 3, unit C094, workflow run `wf_62dd63af-df3`; an honest test of the scenario was red on unchanged code)

## Symptom

None seen. `podman rmi` refuses an image a running container uses, and
`radiobox_image_cache_keep` is 2, so the image a service is still running is
never removed. The cost is only that the order the spec promises is not the
order the deploy runs, and that the test written to guard it is inert.

## What the spec says

`pi-deployment/superseded-builds-are-reclaimed`
(`openspec/specs/pi-deployment/spec.md:314`): when a deploy completes and the
services restart onto their new images, at most `radiobox_image_cache_keep`
images remain per repository. The requirement prose says pruning SHALL occur
only after the restarts.

## What the code does

`deploy/ansible/update.yml:26-27` runs `image_delivery` before
`quadlet_install`, so `image_delivery`'s handlers come first in the play's
handler list. A `notify: restart <service>` runs the last-loaded handler of
that name, which is the one in `quadlet_install/handlers/main.yml:6-61`.
"podman images — prune superseded radiobox builds"
(`image_delivery/handlers/main.yml:467`) therefore fires before the restarts
that actually happen. It also fires before "image loads — fail if any podman
load failed" (`:490`), so it runs on a deploy whose load failed.

`test_prune_runs_after_the_restart_handlers`
(`deploy/_lib/tests/test_prune_images.py:175`) compares the prune against
`image_delivery`'s own `restart airplay` handler (`:448`), which a notify never
runs. It passes whatever the real order is.

## Build

Decide the side first; both are small.

- **Move the prune** so it runs after the effective restarts (for example a
  final role or a `post_tasks` step in `update.yml`), keeping the load-failure
  check ahead of the restarts, where its comment says it must stay. Then the
  spec is right as written.
- **Or keep the order** and correct the spec prose to say the prune runs
  before the restarts and relies on `podman rmi` refusing in-use images. If so,
  do that from the main session, not from this ticket: this ticket does not
  edit `openspec/specs/`.

Either way, fix the test so it compares against the handler a notify really
runs, and show it red on the wrong order.

## Test surface

`deploy/_lib/tests/test_prune_images.py` (parse the YAML; resolve handler names
the way Ansible does: last loaded wins, play order is role order). Failing test
first, mutation-test it, tag it with the scenario id, record it with
`python3 scripts/spec_trace.py apply` and `promote --method mutation`, and
remove the scenario's line from `.scratch/spec-traceability/SET-ASIDE.tsv`.

Not verified here: the handler order was read from the files, not observed in a
deploy log. A `make deploy-vm` log shows the real order; check it before
moving anything.

## Comments


- 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic): Moved the loaded-image prune so it runs after the restarts that actually happen. The two handlers listening on "prune podman images" ('podman images — prune superseded radiobox builds' and 'log prune result') now live in a new file, deploy/ansible/roles/service_lifecycle/handlers/main.yml. In update.yml and bootstrap.yml that role loads after quadlet_install, so its handlers run after quadlet_install's `restart <svc>` handlers. The load-failure `fail` handler stays in image_delivery (halts before any restart); per-service tarball prune is still gated on that service's load; pruner script still installed by an image_delivery task; no spec edited. Stale comments in image_delivery/handlers/main.yml rewritten.
  Test (written first): deploy/_lib/tests/test_prune_images.py::PruneWiringTests::test_prune_runs_after_the_restart_handlers (rewritten) uses _play_handlers for both playbooks and checks the prune follows the last `restart <svc>` handler; red on old code, green after. Mutation: 3 mutations in the diff, all red. PrunerRefreshTests and test_pi_deployment_image_cache_keep_bound repointed at the new file.
  Traceability: tag `# spec: pi-deployment/superseded-builds-are-reclaimed`, SET-ASIDE row removed, apply + promote --method mutation + scan --update-baseline; ledger row verified.
  Gate: make test-local exit 0. Proof is structural only; no playbook run, real order is only observable on a VM deploy. Deferred: none.
