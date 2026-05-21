## Why

`whatsapp_image_tag` is pinned to the upstream whatsmeow SHA (`v0.2.0-ba18647{{ whatsapp_dirty_suffix | default('') }}`) and uses `dirty_suffix` to bust the cached tarball only while local changes are *uncommitted*. The moment a patch under `deploy/whatsapp/` is committed — exactly when it needs to be in prod — `whatsapp_dirty_suffix` empties, the tag resolves back to the pre-patch `v0.2.0-ba18647`, the `creates:` short-circuit on the cached tarball fires, and `podman load` ships the un-patched image. `make deploy-pi` reports `changed=0` with no warning, and only a user-visible feature failure (WhatsApp inbound silently dropping) eventually surfaces the regression. Burned ~18 hours of the `add-whatsapp-control` inbound surface in Phase 3 (2026-05-17 → 2026-05-18). The structural fix is small: include the last-commit SHA touching `deploy/whatsapp/` in the tag (the same pattern every other locally-built service already uses).

## What Changes

- WhatsApp's tag schema changes from `v0.2.0-<upstream_short>{{ dirty_suffix }}` to `v0.2.0-<upstream_short>-<local_short>{{ dirty_suffix }}`, where `<local_short>` is the most-recent commit SHA touching `deploy/whatsapp/**` (the same `_service_last_commit_map['whatsapp']` value the role already computes for the deploy manifest).
- Committing a patch under `deploy/whatsapp/` therefore changes the tag, invalidates the `creates:` cache hit, and forces a rebuild that includes the patch.
- The dirty-suffix path stays — it still buys WIP iteration without committing.
- Spot-checked: the other locally-built services (`chromium`, `resolver`, `orchestrator`, `piper`, `wakeword`) already encode their local tree via `<svc>_source_rev` (`_service_last_commit_map[svc]` + dirty suffix). They are not affected. The gluetun and librespot tags pull pre-built upstream images with no local patches — also unaffected.
- The `pi-deployment` spec section that currently documents the tag scheme as `<git-short-sha>` / `<git-short-sha>-dirty-<epoch>` for clean/dirty trees needs an explicit clause covering services that combine an upstream pin with local patches (whatsapp today; any future service that does the same): the local-tree portion of the tag MUST track local patch content, not just the upstream pin.

## Capabilities

### New Capabilities
- *(none — this is a fix to an existing capability)*

### Modified Capabilities
- `pi-deployment`: the image-tag scheme requirement must guarantee that committed changes under `deploy/<service>/` always change the resolved image tag — even for services whose tag combines an upstream pin with a local-tree component. Today it does not for `whatsapp`, which silently strands committed local patches.

## Impact

- **Code**: `deploy/ansible/inventory/group_vars/all.yml` (whatsapp tag template) and `deploy/ansible/roles/image_delivery/tasks/main.yml` (compute `whatsapp_local_rev` alongside the existing `whatsapp_dirty_suffix`; surface it in the deploy manifest entry on line 116).
- **Specs**: `openspec/specs/pi-deployment/spec.md` — the existing "image-tag scheme" clause grows a sub-requirement.
- **Runtime / deployment**: zero runtime change. First deploy after this lands will rebuild the whatsapp image once (because the tag changes), then subsequent deploys are unaffected. No Quadlet change, no container restart pattern change. Phase 3 (current).
- **External dependencies**: none.
- **Backwards compat**: the cached tarball under the old tag (`radiobox-whatsapp-v0.2.0-ba18647.tar`) is no longer referenced — it will age out via the existing `radiobox_image_cache_keep` retention. No migration step.
