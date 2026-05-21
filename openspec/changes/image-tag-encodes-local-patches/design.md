## Context

The `image_delivery` role already computes, for every locally-built service, `<svc>_source_rev = _service_last_commit_map[svc] + dirty-suffix`. This is the "git history of build inputs" model that `pi-deployment` calls "content-stable per-service tags": commit a change touching `deploy/<svc>/` or its source tree and the rev mechanically changes, busting the `creates:` cache hit and forcing a rebuild.

WhatsApp is the only service that opts out. Its tag in `group_vars/all.yml` is:

```yaml
whatsapp_image_tag: "v0.2.0-ba18647{{ whatsapp_dirty_suffix | default('') }}"
```

The `ba18647` segment is the upstream whatsmeow commit SHA (`whatsapp_bridge_commit_sha[:7]`), bumped manually when we want a new upstream version. Local patches in `deploy/whatsapp/patches/` are encoded by `whatsapp_dirty_suffix` (`-dirty-<epoch>`) only when uncommitted. The deploy manifest entry at `image_delivery/tasks/main.yml:116` follows the same shape: `v0.2.0-{{ whatsapp_bridge_commit_sha[:7] }}{{ whatsapp_dirty_suffix }}`.

The structural bug: committing a patch under `deploy/whatsapp/` clears the dirty map, the suffix empties, the tag resolves to `v0.2.0-ba18647` — which the previous (pre-patch) build already cached as `radiobox-whatsapp-v0.2.0-ba18647.tar`. The `creates:` guard at `image_delivery/tasks/main.yml:248` fires, the build is skipped, the stale tarball ships, and `make deploy-pi` reports `changed=0`. Detected on the kitchen Pi by `podman exec radiobox-whatsapp grep -aoc radiobox /usr/local/bin/whatsapp-bridge` returning 0 — the patched code was absent from the running binary for ~18 hours.

The other services don't have this problem because their rev IS the local-commit SHA. WhatsApp needs the same property *added on top of* the upstream pin, because the upstream pin alone is a manual knob, not a content hash.

## Goals / Non-Goals

**Goals:**

- Committing any patch under `deploy/whatsapp/**` MUST change `whatsapp_image_tag` and bust the build cache.
- The upstream-pin segment (`ba18647`) MUST remain operator-controlled — bumping it is still the way to take a new whatsmeow version. The fix adds a local-content segment alongside; it does not change how the upstream pin works.
- The dirty-suffix iteration path stays — uncommitted WIP still gets a `-dirty-<epoch>` tag so the build reruns each time.
- Mechanism stays in the same module (`image_delivery` role) and follows the same idiom as the other five services. No new infrastructure.

**Non-Goals:**

- Reworking the `ansible_date_time.epoch` fact-cache problem (`feedback_ansible_fact_cache_image_tag` memory). That is a separate, adjacent bug; this change doesn't touch the role's fact-cache plumbing.
- Touching `chromium`, `resolver`, `orchestrator`, `piper`, `wakeword` tags — those already use `<svc>_source_rev` derived from `_service_last_commit_map[svc]` and have the desired property.
- Touching `gluetun` or `librespot` tags — those pull pre-built upstream images with no local patches, so there's nothing to encode.
- Auto-detecting the set of services that combine an upstream pin with local patches. Today that set is `{whatsapp}` and is small enough to enumerate explicitly. Generalising can wait until the second such service appears.

## Decisions

### Decision 1: include the last-commit SHA touching `deploy/whatsapp/**` in the tag, not a hash of the build context

The proposal originally floated `p<hash_of(Containerfile + patches/**)>`. The simpler and more consistent choice is to use `_service_last_commit_map['whatsapp']` — the value the role *already computes* for the deploy manifest entry on line 116. The other five locally-built services consume exactly this value via their `<svc>_source_rev` variable.

Why:

- Zero new infrastructure. The role already runs `git log -1 --format=%h -- deploy/whatsapp/` for the manifest line; we just need to also expose it as a tag component.
- Consistency: a single mental model across all six locally-built services ("rev tracks the last commit touching the service's build inputs"). The whatsapp special case becomes "this service's rev includes an extra upstream-pin segment", not "this service is a structural outlier".
- A content hash would change the tag for whitespace-only edits and merge noise; the last-commit SHA reflects actual development intent.

The new tag shape:

```yaml
whatsapp_image_tag: "v0.2.0-ba18647-{{ whatsapp_local_rev }}{{ whatsapp_dirty_suffix | default('') }}"
```

where `whatsapp_local_rev` is set in the role alongside `whatsapp_dirty_suffix`:

```yaml
whatsapp_local_rev: "{{ (_service_last_commit_map['whatsapp'] | trim) or _head_short_sha }}"
```

(Same `or _head_short_sha` fallback the other five services use for "first commit on a new path" — see the `Scenario: First commit on a new service path falls back to HEAD` already in `pi-deployment`.)

Concrete example, after this change:

| State | Today | After |
|---|---|---|
| Clean tree, patch committed in `<commit-A>` | `v0.2.0-ba18647` | `v0.2.0-ba18647-A` |
| Clean tree, patch updated in `<commit-B>` | `v0.2.0-ba18647` (cache hit, stale) | `v0.2.0-ba18647-B` (cache miss, rebuilds) |
| Dirty tree mid-iteration | `v0.2.0-ba18647-dirty-<epoch>` | `v0.2.0-ba18647-<last-commit>-dirty-<epoch>` |
| Upstream bump only (commit changes `whatsapp_bridge_commit_sha`) | `v0.2.0-<new-bridge-sha>` | `v0.2.0-<new-bridge-sha>-<commit-that-bumped>` |

The last row is incidentally an improvement: today bumping the upstream pin via a commit that touches *only* `group_vars/all.yml` does NOT touch `deploy/whatsapp/`, so `_service_last_commit_map['whatsapp']` doesn't change — meaning the previous local-rev segment lingers in the tag. To keep "upstream pin bump must change the tag" true, `_service_path_map['whatsapp']` (in `image_delivery/vars/main.yml`) MUST include the line in `group_vars/all.yml` that defines `whatsapp_bridge_commit_sha`. Practically that means adding `deploy/ansible/inventory/group_vars/all.yml` to the whatsapp path map, OR storing `whatsapp_bridge_commit_sha` in a service-specific file (e.g. `deploy/whatsapp/upstream.yml`) loaded by the role. Decision: store the upstream pin in `deploy/whatsapp/upstream.yml` and `include_vars` it from the role. This keeps the whatsapp path map a single directory (`deploy/whatsapp/**`) and matches how each service "owns its own metadata".

### Decision 2: keep the per-service path-map model exactly as-is

The `_service_path_map` mechanism in `image_delivery/vars/main.yml` is already the single source of truth for "what files belong to a service's build inputs". The fix uses it unchanged — we just need the whatsapp path map to additionally include `deploy/whatsapp/upstream.yml` (per Decision 1) so an upstream bump also touches the service's tracked surface.

No need to introduce a new mechanism like "build-context hash" or "patches manifest". The existing model already says what we want; whatsapp was just opting out of it.

### Decision 3: cached old tarball is left to age out, no migration

The existing `radiobox_image_cache_keep` retention (default 2) already prunes old tarballs after every successful deploy. The first deploy after this change ships will write the new `v0.2.0-ba18647-<commit>` tarball and prune `radiobox-whatsapp-v0.2.0-ba18647.tar` on the second-next deploy (or immediately if it falls outside the keep window). No special migration step.

The `verify-pi` role's existing assertion that the locally-tagged image's rev matches `git log -1 -- <paths>` (`pi-deployment` spec line 248) covers the new whatsapp tag for free, provided whatsapp's path map includes the upstream pin file.

## Risks / Trade-offs

[**Risk**] The role's "fall back to `_head_short_sha` when `_service_last_commit_map[svc]` is empty" path could in theory resolve `whatsapp_local_rev` to a HEAD SHA that doesn't actually represent a whatsapp-touching commit. → Mitigation: this is the same fallback the other five services use today (see existing `Scenario: First commit on a new service path falls back to HEAD`); it only fires when the service path has zero history, which for whatsapp would mean the deploy directory was just added in this commit. Acceptable.

[**Risk**] Moving `whatsapp_bridge_commit_sha` out of `group_vars/all.yml` into `deploy/whatsapp/upstream.yml` adds an `include_vars` call to the role and a second file the operator has to update for a version bump. → Mitigation: minor friction; documented in `deploy/whatsapp/README.md`. The alternative — putting `group_vars/all.yml` in whatsapp's path map — is worse because it scopes a global file to one service and creates spurious "deploy/whatsapp changed" signals when any unrelated variable in `all.yml` is edited.

[**Risk**] First deploy after the fix lands will be a forced rebuild of the whatsapp image (tag changes), which is ~30 s of `go build` against the cached git clone. → Mitigation: negligible; happens once.

[**Risk**] The role-summary "action=built|reused" line for whatsapp will show `built` on the post-merge deploy where every other service shows `reused`. Could be momentarily confusing. → Mitigation: that's the right thing — the *current* behaviour where the role reports `reused` while serving a stale image is the bug being fixed.

[**Risk**] If a future service is added that also combines an upstream pin with local patches (analog of whatsapp), it could repeat the same opt-out unless the new pattern is documented. → Mitigation: the modified spec requirement makes the obligation explicit ("services that combine an upstream pin with local patches SHALL include a local-tree component"); future-service authors hit it before re-introducing the bug.

## Migration Plan

1. Land the change. First post-merge `make deploy-pi` rebuilds the whatsapp image at `v0.2.0-ba18647-<commit>` and ships it. Verify with `podman exec radiobox-whatsapp grep -aoc radiobox /usr/local/bin/whatsapp-bridge` returning >0 (i.e. the inbound-webhook patch is in the running binary).
2. No rollback procedure beyond `git revert` on the change commit; the previous tarball is still in the cache for several deploys.

## Open Questions

*(none)*
