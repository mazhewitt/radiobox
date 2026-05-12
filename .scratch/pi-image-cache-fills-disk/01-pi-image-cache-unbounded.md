# Pi image cache `/var/cache/radiobox/images/` grows unbounded

Status: needs-triage
Reported: 2026-05-11
Reporter: mazda

## Symptom

`make deploy-pi` failed mid-transfer with:

```
dd: error writing '/home/mazhewitt/.ansible/tmp/.../.source.tar': No space left on device
```

Investigation showed `/var/cache/radiobox/images/` had accumulated **~44 GB** of historical image tarballs — every dirty-deploy from the past week left its own copies of every service (chromium ~795 MB, resolver ~696 MB, wakeword ~542 MB, orchestrator ~530 MB, piper ~215 MB) on the Pi. The 58 GB SD card hit 100% full with 409 MB free, and the next image transfer ran out of room.

Manual cleanup (kept the 2 most recent tarballs per service, deleted the rest) freed ~40 GB and the deploy was retried.

## Why this matters

The Pi will hit "no space left" again after ~10 more dirty deploys. The error mode is not graceful — the orchestrator/wakeword/resolver tarballs are large and the failure happens mid-transfer, leaving the Pi in a half-deployed state.

## Suspected area

`deploy/ansible/roles/image_delivery/` — the role copies tarballs into `/var/cache/radiobox/images/` keyed by image tag (git-short-sha + dirty-epoch) but never prunes older versions. Each dirty deploy from a fresh git working tree produces a new tag and a new tarball; nothing reaps the old ones.

## Asks

- Retention policy: keep **current + 1 rollback** per service. Anything older gets pruned at deploy time (before the new image is copied, so we don't transfer-then-fail-then-fail-to-rollback).
- Prune happens after the new image is verified loaded into podman, not before — otherwise a mid-deploy failure leaves us with no usable image.
- Same fix applies to the laptop's local `.cache/radiobox/images/` for symmetry (it doesn't fail because Macs have larger disks, but the principle is the same).
- Bonus: surface a one-line summary at the end of `make deploy-pi`/`make deploy-utm` of which old tarballs were reaped and how much disk was freed.

## Related

`pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md` — same role, separate symptom (everything ships even when unchanged). A retention policy doesn't fix that, but both probably want addressing together.
