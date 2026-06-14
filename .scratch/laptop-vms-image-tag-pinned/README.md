# Image tags pinned in laptop_vms/pi group_vars defeat dynamic rev-tagging

Status: resolved (2026-06-14) — pins removed + post-deploy image-freshness witness added; see `## Resolution` below
Last bite: 2026-05-25 (third recorded incident — see `## Incident log` below)

## Resolution (2026-06-14)

Shipped two of the three "Sharper scope" parts directly (no OpenSpec change —
value-only group_vars + an update.yml post_task, both re-applied every deploy):

1. **Pins removed.** Deleted the literal `chromium_image_tag` / `piper_image_tag`
   / `wakeword_image_tag` pins from
   `deploy/ansible/inventory/group_vars/laptop_vms.yml`; they now fall through to
   the dynamic rev-tag defaults in `all.yml` like resolver/orchestrator already
   did. Confirmed `radiobox_pi.yml` carries no such pins (so the 2026-05-23 mode
   was laptop_vms-only). The chromium pin's cosmetic `-en-gb` suffix was nothing —
   only the pin line referenced it; the container template reads `chromium_image_tag`
   indirectly. Closes the 2026-05-23 mode.

3. **Post-deploy image-freshness witness.** Added to `update.yml` post_tasks
   (after a `meta: flush_handlers` so containers reach their final image): a loop
   that asserts each source-built container's `.ImageName` equals the
   `localhost/radiobox-<svc>:<svc>_image_tag` that `image_delivery` just computed
   this play. A mismatch fails the deploy loudly. This turns the **residual**
   2026-05-25 layer-dedup mode from silent-stale into a red deploy — "tag-on-
   running-container IS now witnessed against the tag Ansible shipped." Lives in
   `update.yml` (not the verification role) because `<svc>_source_rev` is only in
   scope within the deploy play; `verify.yml` runs standalone and can't recompute it.

### Still open (Part 2 — deliberately deferred, no longer silent)

The `creates:` rebuild gate keying on tag-name rather than source-content (the
root mechanism behind the 2026-05-25 dirty→commit layer-dedup race) is **not**
fixed. It now fails LOUDLY via the witness above instead of shipping stale bytes,
so the urgency is gone. If it recurs, the clean fix is option (b) from "Sharper
scope": suffix the tarball filename with a content hash
(`git ls-tree -r HEAD -- <paths> | sha256sum` + uncommitted-diff hash) so the
`creates:` guard becomes content-addressed. Tracked as a follow-up here.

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

## Incident log

This issue keeps biting and the symptoms differ per incident — worth
recording each one so the next debug starts ahead of where the previous
one left off.

### 2026-05-23 — `defer-speech-ack-with-tick` (laptop_vms pins, wakeword)

Original report (above). Pin in `laptop_vms.yml:51` held
`wakeword_image_tag` at `v1.0.0-20260512g` while the satellite code
had moved on. `make deploy-utm` shipped clean (`changed=0`), `/health`
was missing fields, container was 11 days stale. ~15 min to diagnose.

### 2026-05-25 — `control_lights_skill` orchestrator deploy (different mode)

Different failure mode, same family. The orchestrator tag is NOT
pinned in group_vars (it's computed from `orchestrator_source_rev` in
`all.yml`), but the `creates:` guard on the tarball cache had the
same blast radius. Sequence:

1. Earlier in the day, `make update-pi` ran on a dirty tree (changes
   under `crates/radiobox-orchestrator/**` not yet committed). Tag
   computed as `eb0afa0-dirty-1779699595`. Image built. Tarball saved
   at `.cache/radiobox/images/radiobox-orchestrator-debian-bookworm-eb0afa0-dirty-1779699595.tar`,
   shipped to the Pi.
2. Work continued; significant additional code landed (full
   aggregator-path plumbing, critic-fix rewrites — material
   behavioural changes).
3. `git commit` produced SHA `b365e3e`. Tree was now clean. Tag
   computed as `b365e3e` (no -dirty suffix).
4. `make update-pi` ran. Ansible's `creates:` guard checked for
   `.cache/.../radiobox-orchestrator-debian-bookworm-b365e3e.tar` —
   didn't exist — so it DID try to build. But podman's content-
   addressed layer cache returned the SAME image hash as the prior
   dirty build (`421925338f1a`), because nothing podman could see had
   changed at the layer level. Tarball was saved under the new
   `b365e3e` tag, shipped to the Pi.
5. On Pi: `b365e3e` tag now resolves to the same hash as the earlier
   dirty tag. Container restarted onto the "new" image. In THIS case
   the image content happened to include the committed code (because
   the dirty build at step 1 included everything-up-to-then, and the
   post-step-1 work happened to be byte-identical at the layer level
   to the committed state at step 3). But that's coincidence — if
   the post-step-1 work had touched any code path that affected the
   build layer differently, the Pi would silently be running stale
   bytes with a fresh-looking tag.

Diagnosing cost: ~10 min of `podman inspect` / `podman images` /
`/mcp/tools` probing. The empirical proof was hitting `/mcp/tools`
and confirming the new `control_lights_zone_set` tool was present —
serendipitously the failure didn't materialise.

### Common pattern

In both incidents, the deploy "succeeded" by the playbook's lights
(`changed=0` or `changed=N` for unrelated tasks). The operator has no
signal that the image bytes might not match the tag. The mechanism
differs (pin vs cache vs layer-dedup) but the contract failure is
identical: **tag-on-running-container is not a witness for content-of-
running-container.**

## Sharper scope (now that we have two data points)

The pin removal in the original "Scope" section is still right, but
underspec'd. A more complete fix has three parts:

1. **Remove the literal pins** (`wakeword_image_tag`, `piper_image_tag`,
   `chromium_image_tag` in `laptop_vms.yml` and `radiobox_pi.yml` if
   present) — fall through to the `all.yml` dynamic values. Addresses
   the 2026-05-23 mode.

2. **Stop using `creates:` as the rebuild gate** for image tarballs —
   it caches off the tag name, not off the source-tree content. Two
   defensible alternatives:
   - **a)** Make the rebuild always happen but rely on podman's
     content-addressed cache to fast-path no-op rebuilds. Wastes ~1s
     per service per deploy; bulletproof.
   - **b)** Replace the `creates:` guard with a content-hash check:
     compute a stable hash of the source tree under the service's
     paths (`git ls-tree -r HEAD -- crates/radiobox-orchestrator | sha256sum`,
     plus a hash of any uncommitted diff) and use THAT as the tarball
     filename suffix. Then the `creates:` guard is sound.

3. **Add a post-deploy assertion** that the running container's image
   ID matches what Ansible just shipped. Cheap to write
   (`podman inspect | jq` after the service restart task), expensive
   in operator-trust value: every deploy ends with a green
   "image-id-matches" line or a loud red mismatch.

## Open questions

- Why doesn't podman's `--pull never` plus the tag-rename produce a
  visible error when the tag's image hash changes underneath a
  running container? It just keeps running the old image. (Probably
  intentional behaviour, but worth confirming.)
- For the orchestrator-specific 2026-05-25 mode: is there a way to
  detect the "dirty build under a different tag" race at deploy time?
  E.g. an Ansible task that refuses to deploy if the git tree is
  dirty AND the operator hasn't passed `ALLOW_DIRTY=1`.

## Related

- Memory: `feedback_image_tag_pinned_in_group_vars` (covers the 2026-05-23 mode)
- Memory: `feedback_ansible_fact_cache_image_tag` (related but distinct
  failure mode — the fact cache stales `ansible_date_time.epoch`,
  separate from the pin)
- `deploy/ansible/roles/image_delivery/tasks/main.yml` — dynamic
  rev-tag computation (currently overridden by group_vars pins for
  wakeword/piper/chromium; orchestrator path uses dynamic tags but
  the `creates:` guard has the cache-vs-content gap described above)
- `deploy/ansible/inventory/group_vars/laptop_vms.yml:49-51` — the
  literal pins (wakeword/piper/chromium)
- `.scratch/control-lights-skill/` (closed; the 2026-05-25 incident
  surfaced during this change's Pi deploy)
