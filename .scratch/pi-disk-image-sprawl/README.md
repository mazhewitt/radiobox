# Deploys never prune the loaded podman image store — the Pi filled to 94%

Status: resolved (verified on a real `make update-pi`, 2026-08-01 — see
"Verified live" below)
Reported: 2026-07-31
Reporter: mazda (found while diagnosing [[librespot-connect-session-drift]])
Epic: [[self-healing-unattended-operation]]

## Problem

`image_delivery` bounds the image **tarballs** in `/var/cache/radiobox/images/`
(`radiobox_image_cache_keep`, default 2 per service). Nothing bounded the
images those tarballs are *loaded into*. Every deploy added roughly 1.9 GB to
`/var/lib/containers/storage` and nothing ever removed it.

Measured on the Pi 2026-07-31:

```
/dev/mmcblk0p2   58G   52G  3.9G  94% /
Images  332 total, 11 active, 34.83GB, 29.86GB reclaimable (86%)
```

195 of those images were over a month old. At ~1.9 GB per deploy the box was
about two deploys from a full root filesystem.

## Why this matters beyond disk space

journald enforces `SystemKeepFree` (~15% of the filesystem) **ahead of** its own
`MaxRetentionSec`. With 3.9 GB free on a 58 GB card it had vacuumed every
archived journal: only the active `system.journal` remained, and the oldest
entry on the whole box was from 16:31 that same day.

So `Storage=persistent` + `MaxRetentionSec=1month` in `journald.conf` was
silently delivering **a few hours**. `CONTEXT.md` still claims "~30d on-box".

That is how this surfaced: diagnosing the librespot fault needed the previous
evening's journal, and it was gone. Every timeline in that issue had to be
reconstructed from Loki. The disk problem was quietly disabling the on-box half
of the observability story.

## Fix

`deploy/ansible/roles/image_delivery/files/radiobox-prune-images.sh`, run from a
`prune podman images` handler declared **after** the restart handlers (so a
freshly-loaded image is already claimed by a running container and cannot be
reaped by its own deploy). Keeps `radiobox_image_cache_keep` builds per
`localhost/radiobox-*` repository, matching the tarball retention.

Notes worth keeping:

- `podman images --format json` emits **one entry per tag**, repeating the Id.
  On the Pi that was 33 entries for 26 images, one listed three times. Counting
  entries rather than images lets a single 3-tag build consume the whole keep
  budget and evict genuinely distinct newer builds — i.e. silently destroy the
  rollback targets the retention exists to preserve. The selector de-duplicates
  by Id first; `test_a_multi_tagged_image_consumes_one_keep_slot_not_one_per_tag`
  guards it.
- In-use protection is delegated to `podman rmi`, which refuses an image a
  container is using. That preserves the "never leave zero usable images"
  invariant from the pi-deployment spec without re-implementing it.
- Third-party images (gluetun, librespot, alloy) are never proposed for
  removal — reaping them would force a re-pull on every deploy.

Selection logic is unit-tested via `--select` (stdin JSON → ids to remove), the
same testable-script pattern as the driftwatch matcher:
`deploy/_lib/tests/test_prune_images.py`.

## Applied live 2026-07-31

`podman image prune -a -f --filter until=168h` (kept the last week of builds as
rollback targets): 332 → 33 images, disk 94% → 44%, 31 GB free, all 11
containers healthy afterwards.

## Verified live 2026-08-01

The open question above — does the handler fire on a real deploy, with a sane
kept/removed set — is answered. First real `make update-pi` after landing
(`ok=203 changed=36 failed=0`):

```
radiobox-prune-images: removed 11 superseded image(s), 7 refused (in use), keep=2 per repository
radiobox-prune-images: TYPE       TOTAL   ACTIVE   SIZE       RECLAIMABLE
radiobox-prune-images: Images     28      11       7.757GB    2.794GB (36%)
```

The 7 refusals are the intended behaviour, not an error: in-use protection is
delegated to `podman rmi`, which declines an image a container is using, so the
never-leave-zero-usable-images invariant held without the script re-implementing
it. Disk sat at 46% (30 GB free) afterwards and all containers stayed healthy —
so a deploy now returns roughly what it consumes instead of adding 1.9 GB
permanently.

## Follow-ups

- `CONTEXT.md` says Pi journals are persistent for ~30 days (commit `8c91aa4`).
  That is only true while the disk has headroom. Worth either re-wording, or
  adding a disk-headroom check to `verify-pi` so the guarantee is enforced
  rather than assumed.
- Nothing alerts on Pi disk usage. A `device-health` signal would have caught
  this months before it started eating the journal.
