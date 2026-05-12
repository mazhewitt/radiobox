## Context

The image-delivery role builds arm64 container images on the control machine, exports each as a `.tar` under `.cache/radiobox/images/` keyed by `radiobox_source_rev` (git short SHA, or `<sha>-dirty-<epoch>` for dirty trees), then copies the tarball to `/var/cache/radiobox/images/` on the target and loads it into podman via a handler. See [`deploy/ansible/roles/image_delivery/tasks/main.yml`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml) and [`deploy/ansible/roles/image_delivery/handlers/main.yml`](../../../deploy/ansible/roles/image_delivery/handlers/main.yml).

The tag scheme is content-derived by design — any commit or dirty deploy produces a new tag, which invalidates the `creates:` guard and forces rebuild + redeploy. That property is load-bearing for correctness ("never silently ship the same tag for different code") and is preserved by this change.

What is **not** load-bearing — and what this change fixes — is the implicit assumption that the per-tag tarballs on the target are free to retain indefinitely. On a Pi 5 with a 58 GB SD card, after ~a week of dirty-tagged deploys the cache crossed 44 GB and the next `copy` task failed mid-transfer with ENOSPC.

There is a related-but-distinct memory entry, "Ansible fact cache stales image rev tag", describing the *opposite* failure mode: `ansible_date_time.epoch` cached for 1 h causes the same `dirty-<epoch>` value to be reused, making the `creates:` guard skip a rebuild that should have run. Both stem from the dirty-tag epoch behaviour but require different fixes; this change does not touch tagging.

The sibling issue [`pi-deploy-slow-resends-unchanged-containers`](../../../.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md) describes a different symptom — all containers redeploy after a long gap, even when source hasn't changed. That is a transfer-gating question (is the `copy` task gated on local digest, target digest, or just on tag string?). Out of scope here; cache retention does not address it.

## Goals / Non-Goals

**Goals:**

- Bound `/var/cache/radiobox/images/` on the target to **current + 1 rollback** per service (2 tarballs each, 12 total across 6 services). This is the smallest bound that preserves the human-meaningful operation of "roll back to the previous deploy without rebuilding".
- Never leave the target with zero usable tarballs for a service. The prune step MUST run after the new image is verified loaded into podman, not before.
- Keep the role host-agnostic (no `when: inventory_hostname == 'radiobox-pi'` branches), consistent with the `pi-deployment` spec's existing parallelism requirement.
- Make first-run reaping aggressive: the existing ~10 GB backlog on the Pi (≈ ~40 GB pre-cleanup) should drop to ≤ 2 tarballs per service on the very next deploy.
- Leave the deploy run with an audit trail: each prune handler logs the kept-and-removed tarballs, so an operator can review what was reaped.

**Non-Goals:**

- Changing the image-tag scheme. Dirty epochs are still in tags; per-deploy tarball creation is unchanged.
- Changing the transfer gating (which images get re-copied). That is the sibling issue's concern.
- Garbage-collecting the local podman image store on the target (`podman image prune`). Tarballs and loaded images are different storage; this change only addresses the tarballs under `/var/cache/radiobox/images/`. Loaded images are already overwritten in-place when a tarball with the same tag re-loads.
- Bounded growth on the control-machine side (`.cache/radiobox/images/`). Local disk is the developer's machine and is multi-TB; the symptom is target-side.

## Decisions

### Decision: prune in handlers, not in tasks

`image_delivery/handlers/main.yml` is where the `podman load` step runs. Chaining the prune step as a follow-on handler (via `notify:` from the load handler) gives us:

1. **Ordering invariant for free.** Prune cannot fire unless `podman load` succeeded — the deploy log lines for each service read `Copy → Load (changed) → Prune (changed)` in order.
2. **No-op on idempotent runs.** On a deploy where the tag hasn't changed, `Copy` reports `ok` (Ansible checksum match), the `load` handler never fires, and the prune handler never fires. Cache state is unchanged. This means the second of two back-to-back deploys reports zero prunes — matching the existing idempotency invariant in the `pi-deployment` spec.
3. **Per-service isolation.** A load failure for one service does not prevent prunes for the other services. This is desirable: if the orchestrator load fails (e.g. tarball corruption), wakeword and resolver should still complete their prune step rather than leave the disk filling up because of an unrelated failure.

The alternative — a single prune task at the end of the role — was rejected: it conflates "the deploy succeeded" with "every service's load succeeded", and it runs even when no service's tag changed (zero work, but noisier logs).

### Decision: `listen:` pattern, not `block:` in handlers

A first pass at this change wrapped each per-service prune in a `block:` under a named handler (e.g. `- name: prune chromium tarballs / block: [...]`). The from-scratch deployment test failed with `The requested handler 'prune chromium tarballs' was not found` — Ansible's handler parser does not register the outer `name:` of a block as a notifiable handler. Only individual task entries become handlers.

The fix is the documented Ansible idiom for multi-step handlers: each step is its own task with `listen: prune <service> tarballs`. A `notify: prune chromium tarballs` on the load handler fires every task that listens to that event, in file declaration order. Functionally equivalent to a block — same `register` scope, same task ordering — but the parser actually wires up notifies.

Trade-off: the file is now 6 × 4 = 24 listening tasks instead of 6 blocks. Each task name is still service-prefixed (`chromium tarballs — enumerate`, etc.) so per-service grep-ability is preserved. The increased entry count is the cost of using the Ansible-idiomatic notify-listen path.

### Decision: keep = 2, configurable

Two tarballs per service is the smallest bound that satisfies "roll back to the previous deploy without rebuilding the image from source". One tarball would force a control-machine rebuild for any rollback; three or more pay storage cost for rollback depth no operator has ever needed.

Expose the bound as `radiobox_image_cache_keep` in `group_vars/all.yml` so a future operator who wants deeper rollback can raise it without editing the role. Default 2.

### Decision: end-of-play flush, not `meta: flush_handlers` mid-role

A first pass at this change called `meta: flush_handlers` at the end of `image_delivery` on the theory that "subsequent roles should see a bounded cache." The from-scratch deployment test exposed why that's wrong: `image_delivery` and `quadlet_install` both define `restart <service>` handlers with identical names. When the mid-role flush fires, Ansible resolves `notify: restart chromium` and tries `systemctl restart radiobox-bbc-chromium` — but the systemd unit doesn't exist yet because `quadlet_install` (which generates and installs the unit files) hasn't run. The play fails with `Could not find the requested service`.

The end-of-play flush works correctly: by then `quadlet_install` has produced the unit files, the cache prune still fires (in handler-file declaration order: load → prune → restart, per service), and the bounded-cache invariant holds for the next deploy cycle. The "subsequent roles need bounded disk first" rationale turns out to be theoretical — `env_rendering` (env file rendering), `quadlet_install` (template write), and `service_lifecycle` (systemctl unit-state checks) write modest amounts to `/etc/`, `/var/lib/systemd/`, and journals. Nothing approaches the GB-scale that would defeat a prune deferred by a few seconds.

The trade-off is named explicitly: the cache is bounded *after* this deploy completes, not *during*. A theoretical failure mode would be a deploy that pushes the disk to ENOSPC during a later role's writes, before end-of-play flush — but the smallest of those writes is the systemd unit (~kB) and the largest is `service_lifecycle`'s journal entries (~MB). The disk-fill failure mode we're fixing is GB-scale tarball copy, which happens earlier in `image_delivery`. So the prune timing matches the disk-pressure shape.

### Decision: `find` + `state=absent`, not `tmpfiles.d`

A `systemd-tmpfiles` rule with an age-based policy would prune automatically on a timer, even between deploys. Rejected for two reasons:

1. Age-based is the wrong axis. We want "keep the N most recent" (count-based), not "keep things newer than X days". The most-recent tarball must never be reaped, regardless of age — even if you don't deploy for two months.
2. The reaping should be visible in the deploy log, not happen invisibly via timer. An operator who sees free disk drop should see a corresponding prune line in the next deploy, not need to inspect tmpfiles state.

The `ansible.builtin.find` approach reports kept/removed tarballs in the deploy output. That is the audit trail.

## Risks / Trade-offs

- **Risk:** prune handler races with another deploy. If two `make deploy-pi` runs from different workstations were to overlap (unlikely but possible), one could prune the tarball the other is loading. Mitigation: deploys are single-operator; no orchestration around concurrent deploys exists today. Documented as out-of-scope.
- **Risk:** the prune `find` glob is too greedy and removes something it shouldn't. Mitigation: each handler globs by service-specific prefix (`radiobox-bbc-chromium-*.tar`, `radiobox-resolver-*.tar`, …). Verbose-but-symmetric handlers — one per service — make a wrong glob obvious in code review.
- **Risk:** `radiobox_source_rev` re-uses a tag (the Ansible fact-cache bug from memory). If two builds collide on the same dirty epoch, the second load is a no-op, the second prune doesn't fire, and the cache is fine. The pathology there is *not* a cache-retention bug; cache retention is robust to that case.
- **Trade-off:** verbose-but-symmetric handlers (6 nearly-identical blocks) vs. a `loop:` over service names. We chose symmetry: each service's deploy line is independently grep-able in the log, and load/prune pairing is visually obvious. The `loop` form would save ~30 LOC at the cost of a single failure mode being harder to localise.

## Migration plan

- First deploy after this change lands aggressively reaps the existing backlog on the Pi (~10 GB → ~6 GB). The reaping is a single prune-handler firing per service that had a load this deploy; for services whose load is a no-op (tag unchanged), their backlog remains until the next deploy that changes their tag. In practice every dirty deploy changes every tag, so the backlog drains in one cycle.
- No rollback story needed: this change adds retention, doesn't remove or rename anything. Reverting the role removes the prune handlers — old tarballs accumulate again as before.

## Open questions

- Whether to add the same retention to the **control-machine** `.cache/radiobox/images/` directory. The symptom is target-side and the laptop has TB of disk, so this change deliberately leaves the local cache alone. If a developer reports local-disk pressure later, mirror the retention task with `delegate_to: localhost` and a separate `radiobox_image_cache_keep_local` knob.
