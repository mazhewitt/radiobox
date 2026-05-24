# Image tags pinned in laptop_vms/pi group_vars defeat dynamic rev-tagging

Status: needs-triage

## What

`deploy/ansible/inventory/group_vars/laptop_vms.yml` (and almost
certainly `radiobox_pi.yml`) pin `wakeword_image_tag`, `piper_image_tag`,
and `chromium_image_tag` to literal date-letter strings like
`v1.0.0-20260512g`. These overrides win over the dynamic git-rev
computation in `deploy/ansible/roles/image_delivery/tasks/main.yml`
(`wakeword_source_rev` etc., derived from `git log -1 -- <paths>` plus
a `-dirty-<epoch>` suffix when the tree is dirty).

The image_delivery role's `creates:` guards key on the resolved tag —
when the pin doesn't change, the tarball already exists in
`.cache/radiobox/images/`, the build is skipped, and the Copy task
finds the target tarball already present, so the loaded image and
running container stay on the old code. `make deploy-utm` reports
`changed=0` (or `changed=7` for unrelated tasks) and walks away.

The dynamic rev-tagging logic was added precisely to avoid this
("Each service's rev is computed from `git log -1 -- <paths>` ... a
commit touching only one service rebuilds and re-transfers only that
service's image"). The literal pins effectively disable it for the
laptop_vms group and (presumably) the Pi.

## Why this matters

It silently ships stale code. Burned 2026-05-23 on the
`defer-speech-ack-with-tick` deploy: implementation done, tests green,
ran `make deploy-utm`, `/health` showed missing fields, container
image was still tagged `v1.0.0-20260512g` — eleven days old.
Diagnosing it cost ~15 min and a wrong-direction fact-cache bust before
the actual pin in `laptop_vms.yml:51` was identified. Fix was a manual
bump to `v1.0.0-20260523a`.

This is a foot-gun every code-touching change has to remember. Memory
`feedback_image_tag_pinned_in_group_vars` now captures the gotcha for
agents, but the underlying mechanism is the real issue.

## Why the pin exists

Comments in `laptop_vms.yml:39-48` say it's intentional — operator-
controlled bumps so a behavioural change forces a container restart.
But the dynamic rev-tag already gives that: the tag changes whenever
`git log -1 -- satellite/` advances OR the tree under `satellite/`
goes dirty. Both conditions are exactly when a restart is wanted.

The pin's stated purpose looks redundant with the role-level logic.
Either the role-level logic is broken in some way I haven't seen yet
(possible — there may have been a historical failure mode that drove
the pin), or the pin is leftover scaffolding from before the
dynamic-rev work landed.

## Scope (if promoted to a change)

1. Audit whether `radiobox_pi.yml` has the same pin (almost certainly
   yes — confirm before deploying §8 of `defer-speech-ack-with-tick`).
2. Decide: remove the pins and let `wakeword_image_tag` /
   `piper_image_tag` / `chromium_image_tag` fall through to the
   dynamic values in `all.yml` — OR keep the pin convention but add a
   pre-deploy lint that fails fast if the satellite source-tree commit
   is newer than the pinned tag's encoded date.
3. If removing the pins, document the rebuild conditions in the
   role's README so operators don't reach for the pin again.
4. Update `feedback_image_tag_pinned_in_group_vars` memory once
   resolved.

## What I'd want to know before promoting

- Why was the pin added? Check `git log -- deploy/ansible/inventory/group_vars/laptop_vms.yml`
  for the commit that introduced the literal tag. Comments say
  "2026-05-09 wakeword shipped new asound.conf ... 2026-05-12
  unified-barge-in" — both before the per-service rev-tagging in
  `image_delivery/tasks/main.yml` (which uses `git log -1 -- <paths>`).
  The pin may simply pre-date the dynamic system.
- Does the `-dirty-<epoch>` suffix work in practice on this layout, or
  does something about how `laptop_vms.yml` flows through the role
  break the dirty detection? Test by removing the pin against a dirty
  satellite tree and seeing what tag is computed.

## Related

- Memory: `feedback_image_tag_pinned_in_group_vars` (newly added)
- Memory: `feedback_ansible_fact_cache_image_tag` (related but distinct
  failure mode — the fact cache stales `ansible_date_time.epoch`,
  separate from the pin)
- `deploy/ansible/roles/image_delivery/tasks/main.yml` — dynamic
  rev-tag computation (currently overridden by group_vars pins)
- `deploy/ansible/inventory/group_vars/laptop_vms.yml:49-51` — the
  literal pins
