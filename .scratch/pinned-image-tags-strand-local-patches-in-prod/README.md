# Pinned image tags strand local patches in prod (whatsapp-bridge case)

Status: needs-triage
Reported: 2026-05-18
Reporter: mazda (surfaced while diagnosing WhatsApp inbound commands silently dropping on kitchen Pi)

## What

The Pi deploy keeps shipping pre-patch images even when local code under
`deploy/<service>/` has changed. Today's instance: the
`radiobox-whatsapp` Quadlet has been pinned to `v0.2.0-ba18647` for 18+
hours despite [3df1ffb](../../.) ("add-whatsapp-control: WhatsApp inbound
command surface") landing yesterday with the `WHATSAPP_INBOUND_WEBHOOK_URL`
patch under `deploy/whatsapp/patches/radiobox_inbound.go`. Inbound family
messages to the `jarvis-control` group reach the bridge, the bridge logs
them, and then nothing happens — the patch that POSTs to the orchestrator
isn't in the binary.

Mechanism (specific to whatsapp; the pattern is general):

1. `deploy/ansible/inventory/group_vars/all.yml:36` defines
   `whatsapp_image_tag: "v0.2.0-ba18647{{ whatsapp_dirty_suffix | default('') }}"`.
   The `ba18647` segment is the *upstream* whatsmeow commit SHA, not anything
   about our local tree.
2. `deploy/ansible/roles/image_delivery/tasks/main.yml:104` sets
   `whatsapp_dirty_suffix` to `-dirty-<epoch>` only when
   `_service_dirty_map['whatsapp']` is non-empty — i.e. only when git sees
   *uncommitted* changes under `deploy/whatsapp/`.
3. Once the patch is committed cleanly to main, dirty-map is empty, suffix
   is empty, tag resolves to plain `v0.2.0-ba18647`.
4. The build task at `image_delivery/tasks/main.yml:248` has a
   `creates:` short-circuit on the cached tarball
   `.cache/radiobox/images/radiobox-whatsapp-<tag>.tar`. That tarball already
   exists from a 5-day-old build of the un-patched code at the same tag.
5. Build skipped. `podman load` ships the cached pre-patch tarball. Quadlet
   `Image=...` resolves to the same name, podman reuses the existing image.
   Service restarts onto unchanged binary. `changed=0` in the play recap.

Net: the moment you commit a patch (which is when you WANT it in prod), the
deploy pipeline silently reverts the tag to the pre-patch one and reuses the
old image. The dirty-suffix path is exactly backwards — it's "fresh tag while
WIP, stale tag once you ship."

This is related to but distinct from [feedback_ansible_fact_cache_image_tag.md](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_ansible_fact_cache_image_tag.md):
that one is `ansible_date_time.epoch` getting cached across hourly runs.
This one is structural — the tag schema doesn't encode the local patches at
all, so even an uncached, fact-busted, fresh build still resolves to the
stale tarball.

## Why it matters

This isn't only WhatsApp:

- Any service where `<service>_image_tag` is `<upstream_pin>{{ <service>_dirty_suffix }}` has the same shape. Spot-check (`grep -rn '_image_tag' deploy/ansible/inventory/group_vars/`) before considering this one-off.
- The failure mode is silent. `make deploy-pi` returns success with
  `changed=0`. Container is running. Health endpoint is green. The patch is
  just absent from the running binary, and only the user-facing feature
  failure (no inbound messages routed) surfaces it.
- Diagnosis required SSHing in, `podman exec` + `grep -ao radiobox` on the
  binary to prove the patch wasn't compiled in. That's not a check anyone
  will do proactively.

## What to do

Two complementary fixes:

1. **Tag must include a hash of local patch content.** Replace
   `v0.2.0-<upstream_sha>{{ dirty_suffix }}` with something like
   `v0.2.0-<upstream_sha>-p<short_hash_of_(Containerfile + patches/**)>`.
   Then any change to `deploy/whatsapp/patches/` or the Containerfile gets a
   different tag, the `creates:` short-circuit doesn't fire, and the build
   reruns. Commits don't reset the tag. Same shape works for any service
   that mixes an upstream pin with local patches.

2. **Immediate unblock for the WhatsApp Pi:** force a fresh build by
   deleting `.cache/radiobox/images/radiobox-whatsapp-v0.2.0-ba18647.tar`
   locally, re-running `make deploy-pi`, and confirming
   `podman exec radiobox-whatsapp grep -aoc radiobox /usr/local/bin/whatsapp-bridge`
   returns >0. (Or temporarily bump the tag string in `all.yml` to force a
   different filename; less surgical.)

Reproduction:

```bash
ssh mazhewitt@radiobox-pi 'sudo podman exec radiobox-whatsapp \
  grep -aoc radiobox /usr/local/bin/whatsapp-bridge'
# Returns 0 → running an un-patched image despite the patch being on main.
```

## Related

- [feedback_ansible_fact_cache_image_tag.md](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_ansible_fact_cache_image_tag.md) — adjacent gotcha, different mechanism.
- [3df1ffb](../../.) — the WhatsApp inbound patch that's been stranded since 2026-05-17.
