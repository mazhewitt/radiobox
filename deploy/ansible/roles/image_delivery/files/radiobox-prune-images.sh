#!/usr/bin/env bash
# Bound the loaded podman image store on a deploy target.
#
# The existing `prune <service> tarballs` handlers bound
# /var/cache/radiobox/images/ (the .tar staging area). Nothing bounded the
# images those tarballs are LOADED into, so every deploy added ~1.9GB to
# /var/lib/containers/storage and nothing ever removed it. Observed on the Pi
# 2026-07-31: 332 images, 34.8GB, 29.9GB of it unused, root filesystem at 94%.
#
# That is not just a disk-space problem. journald enforces SystemKeepFree
# (~15% of the filesystem) ahead of its own MaxRetentionSec, so once the disk
# filled it vacuumed every archived journal — on-box retention collapsed from
# the configured 1 month to a few hours, and the Pi lost the local forensics
# needed to diagnose exactly the kind of intermittent fault that prompted this.
#
# Keeps the newest RADIOBOX_IMAGE_KEEP images per localhost/radiobox-*
# repository and removes the rest. The per-repository keep count is the PRIMARY
# guard for the "never leave zero usable images" invariant (pi-deployment
# spec). `podman rmi` refusing an in-use image is a backstop, not the guarantee:
# Quadlet runs containers with --rm, so a unit that is enabled but stopped has
# no container and its image gets no refusal protection at all. Keep >= 2 is
# what actually preserves a rollback target.
#
# Ordering caveat: images are ranked by BUILD time (`Created`), which is all
# `podman images` exposes — the tarball handlers rank by file mtime, i.e.
# delivery time. These agree on a normal roll-forward and disagree on a
# rollback, where the restored image is oldest by build time. It survives
# because it is running, but it is proposed each deploy and the newer discarded
# builds are not reclaimed. Acceptable while keep is small; revisit if rollbacks
# become routine.
#
# `--select` reads `podman images --format json` on stdin and prints the image
# IDs it would remove, one per line — the unit-testable core
# (deploy/_lib/tests/test_prune_images.py).
set -euo pipefail

KEEP="${RADIOBOX_IMAGE_KEEP:-2}"

log() { echo "radiobox-prune-images: $*"; }

# Newest-first per repository, skip the first KEEP, emit the rest. Untagged
# leftovers (<none>, produced when `podman load` moves a tag off an older
# layer) are always removable and are emitted regardless of KEEP.
select_removable() {
  python3 -c '
import json, sys
keep = int(sys.argv[1])
try:
    images = json.load(sys.stdin)
except (json.JSONDecodeError, ValueError):
    sys.exit(0)
# podman emits ONE ENTRY PER TAG, repeating the Id. Collapse to one entry per
# image first: otherwise a 3-tag build consumes three keep slots and evicts
# genuinely distinct newer builds (seen on the Pi 2026-07-31 — 33 entries for
# 26 images).
unique = {}
for img in images or []:
    unique.setdefault(img.get("Id"), img)
by_repo, dangling = {}, []
for img in unique.values():
    names = img.get("Names") or []
    radiobox = [n for n in names if "/radiobox-" in n]
    if not radiobox:
        # No radiobox tag: either an untagged leftover of ours or a
        # third-party image (gluetun, librespot). Only reap the untagged.
        if not names:
            dangling.append(img)
        continue
    repo = radiobox[0].rsplit(":", 1)[0]
    by_repo.setdefault(repo, []).append(img)
for img in dangling:
    print(img["Id"])
for repo, imgs in sorted(by_repo.items()):
    imgs.sort(key=lambda i: i.get("Created", 0), reverse=True)
    for img in imgs[keep:]:
        print(img["Id"])
' "$KEEP"
}

if [ "${1:-}" = "--select" ]; then
  select_removable
  exit 0
fi

removed=0
refused=0
while read -r id; do
  [ -n "$id" ] || continue
  # A refusal here is usually the in-use backstop doing its job, so it is not
  # an error — but it is counted, because "nothing to remove" and "every
  # removal was rejected" are very different states and both used to print
  # "removed 0".
  if podman rmi "$id" >/dev/null 2>&1; then
    removed=$((removed + 1))
  else
    refused=$((refused + 1))
  fi
done < <(podman images --format json | select_removable)

log "removed ${removed} superseded image(s), ${refused} refused (in use), keep=${KEEP} per repository"
podman system df 2>/dev/null | sed 's/^/radiobox-prune-images: /' || true
