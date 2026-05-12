## Why

`make deploy-pi` re-ships **every** image after any commit, even commits that only touch one service. Reported in [.scratch/pi-deploy-slow-resends-unchanged-containers/](../../../.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md).

Root cause is the tag scheme in [`image_delivery`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml):

```yaml
radiobox_source_rev: <git-short-sha>{-dirty-<epoch> if dirty}
chromium_image_tag:     "debian-trixie-{{ radiobox_source_rev }}"
resolver_image_tag:     "debian-trixie-{{ radiobox_source_rev }}"
orchestrator_image_tag: "debian-bookworm-{{ radiobox_source_rev }}"
piper_image_tag:        "v1.0.0-{{ radiobox_source_rev }}"
wakeword_image_tag:     "v1.0.0-{{ radiobox_source_rev }}"
```

The same `radiobox_source_rev` is spliced into every service's tag. Bumping a single line in `crates/radiobox-orchestrator/` produces a new commit → new short SHA → all six image tags change → every `creates: .cache/.../radiobox-<svc>-<tag>.tar` guard misses → every image rebuilds, re-exports, and copies to the Pi (Ansible `copy:` keys on dest path, which now differs). Podman's layer cache makes the *build* fast, but `podman save` and the LAN transfer of multi-hundred-MB tarballs do not skip.

After a long gap (no recent deploys) the symptom is most painful: nothing on the Pi has the new tag in its filename, so all six transfers fire. A "trivial fix" deploy is dominated by re-shipping five containers whose source hasn't changed.

## What Changes

- **NEW** per-service revision computation in [`image_delivery`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml): for each of `{chromium, resolver, orchestrator, piper, wakeword, whatsapp}` derive a `<service>_source_rev` from `git log -1 --format=%h -- <service-paths>` (the commit that last touched anything under that service's build inputs). The path map is checked into the role.
- **NEW** per-service dirty detection: if `git status --porcelain -- <service-paths>` is non-empty, suffix the service's rev with `-dirty-<epoch>` only for that service. Other services stay on their last-touch SHA.
- **REPLACED** `radiobox_source_rev` indirection in [`group_vars/all.yml`](../../../deploy/ansible/inventory/group_vars/all.yml): `chromium_image_tag` ← `{{ chromium_source_rev }}`, `resolver_image_tag` ← `{{ resolver_source_rev }}`, etc. The single monorepo-wide rev variable is no longer used for these tags.
- **REPLACED** epoch source: `lookup('pipe', 'date +%s')` instead of `ansible_date_time.epoch`. Fact cache (1h TTL) currently re-uses the same epoch on dirty deploys, breaking the very invalidation that `-dirty-` is supposed to provide — see the [`Ansible fact cache stales image rev tag`](../../../docs/agents/issue-tracker.md) memory. Per-service dirty also needs a fresh epoch each run.
- **NEW** end-of-deploy summary task that prints, for each service, which tag was built/loaded and whether the per-service step was `changed` or `ok`. One-liner per service via `ansible.builtin.debug`, driven by the task registers already produced by the build/copy/load steps.
- **PRESERVED** Containerfile contents, `.cache/radiobox/images/` layout, target-side `/var/cache/radiobox/images/` layout, retention bound (sibling `pi-image-cache-retention` change still applies; bound is per-service-tarball-count, unaffected).
- **PRESERVED** the gluetun special case: `gluetun_image_tag` is an upstream pinned version, not derived from monorepo state.
- **PRESERVED** the whatsapp tag layout (`v0.2.0-<bridge-sha>`): already pinned to an external commit, only needs the dirty-suffix change if `deploy/whatsapp/` is locally modified.

## Capabilities

### New Capabilities

None. This is a behaviour refinement on the existing `image_delivery` story.

### Modified Capabilities

- `pi-deployment`: image tags SHALL be content-stable when their service's source has not changed. A deploy whose commit only touches one service SHALL rebuild and re-transfer only that service's image; the other five SHALL skip at the `creates:` guard on the control machine and at the `copy:` checksum on the target.

## Impact

- **Code**: ~40–80 lines in [`deploy/ansible/roles/image_delivery/tasks/main.yml`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml) (six per-service rev computations replacing the single `radiobox_source_rev` block) and ~15 lines in [`deploy/ansible/inventory/group_vars/all.yml`](../../../deploy/ansible/inventory/group_vars/all.yml) (re-pointing each image_tag at its per-service rev). End-of-deploy summary is one extra `debug` task with a small loop.
- **Wire format**: none.
- **Configuration**: per-service path lists live in the role (under `image_delivery/vars/main.yml` or inline). No new host vars.
- **Path map** (initial proposal — adjusted as needed during apply):
  - `chromium`: `resolver/chromium/`
  - `resolver`: `resolver/` (excluding `resolver/chromium/` via `git log` pathspec)
  - `orchestrator`: `crates/`, `Cargo.toml`, `Cargo.lock`
  - `piper`: `tts/`
  - `wakeword`: `satellite/`
  - `whatsapp`: `deploy/whatsapp/`
- **First deploy after this change**: every service will look "stale" relative to the Pi (filenames differ from the existing on-disk tarballs because the tag scheme has changed) and re-transfer once. From the second deploy on, only services whose source changed are rebuilt + transferred.
- **Risk**: Medium-low. Wrong path map produces false negatives (a service's image stays stale despite a real change). Validated by `make test-from-scratch-deployment` (every image present + loaded) plus an explicit unit-style assertion that asks `git log` for the last-touch SHA per service. The sibling `pi-image-cache-retention` retention guarantee continues to hold because it operates on a per-service tarball count, not on the tag content.
- **Operational follow-on**: none. The sibling cache-retention change [`2026-05-12-pi-image-cache-retention`](../../changes/archive/2026-05-12-pi-image-cache-retention/) and the [`Ansible fact cache stales image rev tag`](../../../.scratch/) memory both resolve cleanly with this change in place.

## Phase

Phase 3 (on-host containers). Deployment-role-only change; no container, orchestrator, or resolver code touched.
