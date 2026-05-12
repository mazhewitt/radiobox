## Why

On 2026-05-11 `make deploy-pi` failed mid-transfer with `dd: error writing ... No space left on device`. Investigation: [`/var/cache/radiobox/images/`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml) had grown to ~44 GB on the Pi — every dirty deploy from the past week left its own copy of every service tarball (chromium ~795 MB, resolver ~696 MB, wakeword ~542 MB, orchestrator ~530 MB, piper ~215 MB, whatsapp). The 58 GB SD card hit 100% with 409 MB free and the next image transfer ran out of room. Manual cleanup (keep 2 most recent per service) freed ~40 GB and the deploy was retried.

Reported in [.scratch/pi-image-cache-fills-disk/](../../../.scratch/pi-image-cache-fills-disk/01-pi-image-cache-unbounded.md). The cache grows unbounded because [`image_delivery`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml) keys tarballs by image tag (`<git-short-sha>` or `<git-short-sha>-dirty-<epoch>`) and never prunes older versions. Each dirty deploy from a fresh working tree produces a new tag and a new tarball — nothing reaps the old ones. Same code path runs on UTM but the UTM disk is large enough that the steady-state cost has been invisible there; the Pi's SD card is the forcing function.

Failure mode is non-graceful: the tarball copy fails mid-transfer (the orchestrator/wakeword/resolver tarballs are large), leaving the Pi in a half-deployed state. We will hit this again after ~10 more dirty deploys unless the cache is bounded.

## What Changes

- **NEW** retention step in [`image_delivery`](../../../deploy/ansible/roles/image_delivery/tasks/main.yml): after each per-service `podman load` handler verifies the new tarball loaded successfully, prune older tarballs in `/var/cache/radiobox/images/` for that service so only **current + 1 rollback** (2 tarballs total per service) remain on the target.
- **MODIFIED** ordering invariant: prune runs *after* the `podman load` confirms the new image is in the local podman store, *not* before. A mid-deploy failure must leave us with at least one usable image — never zero.
- **NEW** Ansible-side retention applies to both targets (Pi and UTM). UTM has disk to spare but symmetry keeps the role host-agnostic — no `when: inventory_hostname == 'radiobox-pi'` branch (per the existing pi-deployment spec invariant).
- **PRESERVED** image-tag scheme (`<git-short-sha>` / `<git-short-sha>-dirty-<epoch>`). The cache layout under `/var/cache/radiobox/images/` is unchanged; only the lifetime of older tarballs changes.

## Capabilities

### New Capabilities

None. Cache retention is an operational guarantee on an existing capability.

### Modified Capabilities

- `pi-deployment`: adds a retention requirement to the existing image-delivery story. A `make deploy-pi` cycle SHALL bound `/var/cache/radiobox/images/` to at most 2 tarballs per service after a successful deploy. The bound SHALL hold after dirty-tag deploys, which previously caused unbounded growth.

## Impact

- **Code**: ~30–50 lines in [`deploy/ansible/roles/image_delivery/handlers/main.yml`](../../../deploy/ansible/roles/image_delivery/handlers/main.yml) (or a sibling tasks file) — one find-with-age-sort + delete per service, gated on `load` handler success. No changes to image build, export, copy, or load steps.
- **Wire format**: none.
- **Configuration**: optional `radiobox_image_cache_keep: 2` host var (default 2) so the bound can be loosened if a future scenario wants more rollback depth. No new env vars in containers.
- **Dependencies**: none. Uses `ansible.builtin.find` + `ansible.builtin.file: state=absent`, both already in use elsewhere in the role chain.
- **Deployment**: ships with the standard `make deploy-utm` / `make deploy-pi` flow. First deploy after this change SHALL aggressively prune the existing backlog on the Pi (`/var/cache/radiobox/images/` is currently ~10 GB after manual cleanup, ~44 GB pre-cleanup); the role will reduce it to ≤2 tarballs per service in one pass.
- **Risk**: Low. The prune step runs only after a successful `podman load`, so the worst case (prune step itself fails) leaves the new image loaded and the old tarballs intact — the deploy still succeeds. The interesting failure mode is misordering: pruning before `load` verifies. The tasks order this explicitly.
- **Operational follow-on**: the sibling issue [`pi-deploy-slow-resends-unchanged-containers`](../../../.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md) (every container redeploys after a long gap) is **out of scope** here — that is a tag-stability / transfer-gating question, distinct from cache retention. Filed for a future slice once root cause is confirmed.

## Phase

Phase 3 (on-host containers). Deployment-role-only change; no container, orchestrator, or resolver code touched.
