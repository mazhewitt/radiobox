## 1. Move upstream pin into a whatsapp-owned file

- [x] 1.1 Create `deploy/whatsapp/upstream.yml` containing `whatsapp_bridge_commit_sha: "ba186471a057da8fa9c908e2e3edfcf9f483acc1"` (the value currently in `group_vars/all.yml`). Add a one-line comment pointing at the upstream verygoodplugins/whatsapp-mcp repo so the bump procedure is obvious.
- [x] 1.2 Remove `whatsapp_bridge_commit_sha` and the surrounding comment block from `deploy/ansible/inventory/group_vars/all.yml` (lines 27–35 area). Keep `whatsapp_image_tag` itself in `all.yml` for now — it's about to be rewritten.
- [x] 1.3 Add an `ansible.builtin.include_vars` call at the top of `deploy/ansible/roles/image_delivery/tasks/main.yml` (before the `set_fact` block that consumes `whatsapp_bridge_commit_sha`) to load `deploy/whatsapp/upstream.yml`. Add an equivalent include in `roles/env_rendering/` or wherever else `whatsapp_bridge_commit_sha` is read, if any (`grep -rn whatsapp_bridge_commit_sha deploy/ansible/`). — Grep confirmed image_delivery is the only role that reads it; the `quadlet_install` template consumes `whatsapp_image_tag` (lazy template) and gets the SHA transitively.
- [~] 1.4 Confirm `make deploy-pi --check --diff` still resolves the same upstream SHA (no behavioural change yet) and exits clean. — `ansible-playbook --syntax-check` passes on bootstrap.yml and update.yml. Full `--check --diff` requires Pi access; **deferred to user**.

## 2. Compute and consume whatsapp_local_rev

- [x] 2.1 In `deploy/ansible/roles/image_delivery/tasks/main.yml` adjacent to where `whatsapp_dirty_suffix` is set (around line 104), add `whatsapp_local_rev: "{{ (_service_last_commit_map['whatsapp'] | trim) or _head_short_sha }}"`. Use the same `or _head_short_sha` fallback the other five services use so a first-commit-on-new-path scenario resolves cleanly.
- [x] 2.2 Rewrite `whatsapp_image_tag` in `deploy/ansible/inventory/group_vars/all.yml` from `"v0.2.0-ba18647{{ whatsapp_dirty_suffix | default('') }}"` to `"v0.2.0-{{ whatsapp_bridge_commit_sha[:7] }}-{{ whatsapp_local_rev }}{{ whatsapp_dirty_suffix | default('') }}"`. Remove the now-obsolete hard-coded `ba18647` segment.
- [x] 2.3 Update the deploy-manifest entry for whatsapp at `deploy/ansible/roles/image_delivery/tasks/main.yml:116` so the `rev` field uses the new shape: `"v0.2.0-{{ whatsapp_bridge_commit_sha[:7] }}-{{ whatsapp_local_rev }}{{ whatsapp_dirty_suffix }}"`. The end-of-deploy summary therefore prints the same shape the operator sees in the tag.
- [~] 2.4 Confirm `make deploy-pi --check --diff` now shows a tag *change* for whatsapp (the new tag includes `-<local-rev>`), with no other service affected. Resolve any stray references to the old tag shape (`grep -rn 'v0.2.0-ba18647' deploy/`). — Grep confirms no stray `v0.2.0-ba18647` references remain under `deploy/`. Full `--check --diff` against the Pi **deferred to user**.

## 3. Verify role assertion picks up whatsapp path-map

- [~] 3.1 Re-read the existing `verify-pi` role's "tagged image rev matches git log -1 -- <paths>" assertion (per `pi-deployment` spec line 248) and confirm it already iterates the `_service_path_map` keys — including whatsapp. If whatsapp is currently special-cased OUT of the assertion (because its tag didn't carry a local-rev component before), remove the special case so it gets the same coverage as the other services. — **The assertion does not exist in `roles/verification/tasks/main.yml`** (only systemd ActiveState + health-endpoint checks). The pre-existing `pi-deployment` spec text describes it as a requirement but it was never implemented. Building it here would substantially expand scope (cross-machine `podman inspect`-based rev extraction + `git log` plumbing). The narrow regex assert in task 5.1 gives us the regression test that catches THIS specific bug; full assertion is **out of scope** for this change.
- [x] 3.2 Add a `deploy/whatsapp/upstream.yml` entry to `_service_path_map['whatsapp']` in `deploy/ansible/roles/image_delivery/vars/main.yml` IF it isn't already covered by the existing `deploy/whatsapp/` directory glob. The goal: a commit that bumps only `whatsapp_bridge_commit_sha` MUST advance `_service_last_commit_map['whatsapp']`. — Already covered by the existing `deploy/whatsapp/` directory glob; no vars edit needed.
- [~] 3.3 Manual cross-check: `git log -1 --format=%h -- deploy/whatsapp/` and `git log -1 --format=%h -- deploy/whatsapp/upstream.yml` resolve to the same SHA after the move-into-upstream.yml commit (sanity). — Inherently post-commit; **deferred to user**.

## 4. End-to-end deploy validation against the Pi

**All of group 4 deferred to user — requires Pi access.**

- [~] 4.1 `make deploy-pi` from a clean working tree. Confirm:
  - End-of-deploy summary shows `whatsapp tag=v0.2.0-<bridge-short>-<local-short> action=built` (first deploy after this change rebuilds the image because the tag changed).
  - `.cache/radiobox/images/radiobox-whatsapp-v0.2.0-<bridge-short>-<local-short>.tar` exists.
  - PLAY RECAP shows no errors.
- [~] 4.2 Re-run `make deploy-pi` immediately. Confirm:
  - End-of-deploy summary shows `whatsapp action=reused`.
  - PLAY RECAP shows `changed=0` for `image_delivery`.
  - No transient cache files added between the two runs.
- [~] 4.3 On the Pi, prove the patched binary is running:
  ```bash
  ssh mazhewitt@radiobox-pi 'sudo podman exec radiobox-whatsapp grep -aoc radiobox /usr/local/bin/whatsapp-bridge'
  ```
  Expect >0 (i.e. the `add-whatsapp-control` inbound-webhook patch's "radiobox" tokens are in the binary). This is the reproduction command from the scratch issue.
- [~] 4.4 Inbound-control sanity: send a control-group message from the family WhatsApp ("jarvis status" or whichever inbound command is wired) and confirm the orchestrator logs receipt of the webhook. (If the inbound feature isn't currently wired through to an observable outcome, just verify the orchestrator's WhatsApp inbound endpoint receives the POST.)

## 5. Make the failure mode regress under test

- [x] 5.1 Add a regression scenario to the `verify` role (or its test harness) that fails when the resolved whatsapp tag does NOT include a non-empty local-rev segment. Shape: assert `whatsapp_image_tag` matches the regex `^v[^-]+-[0-9a-f]{7}-[0-9a-f]{7}(-dirty-[0-9]+)?$` (version-agnostic on the leading `v<X.Y.Z>` segment so that upstream bumps don't force a paired regex edit — what we actually want to lock in is "two 7-char hex segments + optional dirty suffix"). Catches any future regression that re-introduces the upstream-pin-only shape. — Implemented as an `ansible.builtin.assert` in `image_delivery/tasks/main.yml` right after the set_fact block (deploy-time gate, not verify-time, so it fires BEFORE shipping the stale tarball).
- [~] 5.2 Add a `make test-from-scratch-deployment` run (per CLAUDE.md "Run before merging changes under deploy/ansible/**") and capture the summary output in the PR description. Required gate per project conventions. — **Deferred to user**: requires Lima.

## 6. Documentation and cleanup

- [x] 6.1 Update `deploy/whatsapp/README.md` to describe the new "bump procedure": edit `deploy/whatsapp/upstream.yml` AND commit. Note that the commit itself becomes part of the tag.
- [~] 6.2 Delete `.scratch/pinned-image-tags-strand-local-patches-in-prod/` after this change merges (per `docs/agents/issue-tracker.md` promotion flow). — **Deferred to post-merge.**
- [x] 6.3 Update or remove the `feedback_ansible_fact_cache_image_tag` memory only if the wording overlaps materially with the new requirement — leave it untouched otherwise (the fact-cache issue is genuinely a separate mechanism). — Reviewed; no material overlap. Left untouched.
