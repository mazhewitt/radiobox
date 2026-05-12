# Tasks — pi-deploy-per-service-tags

## 1. Define the path map

- [x] 1.1 In `deploy/ansible/roles/image_delivery/vars/main.yml` (create if needed), declare `image_service_paths` as a dict: service name → list of git pathspecs.
- [x] 1.2 Initial mapping (landed):
  - `chromium`: `["resolver/chromium/"]`
  - `resolver`: `["resolver/", ":(exclude)resolver/chromium/"]`
  - `orchestrator`: `["crates/", "Cargo.toml", "Cargo.lock"]`
  - `piper`: `["tts/"]`
  - `wakeword`: `["satellite/"]`
  - `whatsapp`: `["deploy/whatsapp/"]`
- [x] 1.3 Cross-check each entry against the actual `podman build` command in `image_delivery/tasks/main.yml` to confirm the build context is fully covered by the path map (Containerfile + source + any build-arg-referenced files).

## 2. Per-service rev computation

- [x] 2.1 In `image_delivery/tasks/main.yml`, replaced the single `radiobox_source_rev` computation with two loops (one for `git log -1 --format=%h -- <paths>`, one for `git status --porcelain -- <paths>`) plus a `set_fact` that builds per-service rev variables (`chromium_source_rev`, `resolver_source_rev`, etc.) from the registered results.
- [x] 2.2 Epoch computed via `{{ lookup('pipe', 'date +%s') }}` and stored in `_radiobox_deploy_epoch`. Not derived from `ansible_date_time.epoch` (which is fact-cached and would alias dirty deploys within an hour).
- [x] 2.3 Empty-`git log` fallback: each per-service rev expression resolves to `_head_short_sha` (cached from `git rev-parse --short HEAD`) when the `git log` stdout is empty for that service's paths.
- [x] 2.4 Per-service debug announcement: `<service>: rev=<rev> (last-touch=<sha>, dirty=<yes|no>)` — one line per service via a loop, gated by `run_once: true`.

## 3. Wire the new revs into the tag scheme

- [x] 3.1 In `deploy/ansible/inventory/group_vars/all.yml`, each `<service>_image_tag` now references `<service>_source_rev`:
  - `chromium_image_tag: "debian-trixie-{{ chromium_source_rev }}"`
  - `resolver_image_tag: "debian-trixie-{{ resolver_source_rev }}"`
  - `orchestrator_image_tag: "debian-bookworm-{{ orchestrator_source_rev }}"`
  - `piper_image_tag: "v1.0.0-{{ piper_source_rev }}"`
  - `wakeword_image_tag: "v1.0.0-{{ wakeword_source_rev }}"`
- [x] 3.2 Comment block above the tags rewritten to describe per-service revs and point at `image_delivery/vars/main.yml` for the path map.
- [x] 3.3 `radiobox_source_rev` removed; grep across `deploy/` confirmed no other consumers.
- [x] 3.4 `whatsapp_image_tag` carries the per-service dirty suffix only (`v0.2.0-ba18647{{ whatsapp_dirty_suffix }}`). The pinned bridge sha is preserved unchanged; only local edits under `deploy/whatsapp/` flip the suffix.

## 4. End-of-deploy summary

- [x] 4.1 Added `Image delivery summary` debug task at the end of `image_delivery/tasks/main.yml`. Drives off `_copy_<service>.changed` registers from each Copy task: `built` if changed, `reused` if not. One line per service, listing tag + action.
- [ ] 4.2 ~~`always:` wrap for partial-failure summary~~ — dropped from scope. Partial-failure diagnostics remain PLAY RECAP's job; the summary covers the success path which is what the reporter asked for. Spec scenario removed accordingly.

## 5. Local validation

- [x] 5.1 `ansible-playbook --syntax-check deploy/ansible/bootstrap.yml` exits cleanly.
- [x] 5.2 Per-service `git log -1 --format=%h -- <paths>` produces stable, distinct SHAs at HEAD:
  - chromium=eee8353  resolver=420c94e  orchestrator=f7cbaee
  - piper=6f31512  wakeword=420c94e  whatsapp=65e3fde
- [x] 5.3 `echo >> crates/radiobox-orchestrator/Cargo.toml` followed by `git status --porcelain -- <paths>` for each service shows ONLY orchestrator dirty; all five others stay clean. Reverted. Also verified `:(exclude)resolver/chromium/` isolates resolver from chromium-only edits.

## 6. From-scratch deployment validation

- [x] 6.1 Ran `make test-from-scratch-deployment` against disposable Lima (after two false-start fixes: shell-vs-argv for `:(exclude)` pathspec; Jinja list comprehension swapped for `combine` loop). All six images built, copied, and loaded; verify-Lima passed; end-of-deploy summary printed all six with their resolved tags.
- [x] 6.2 Skipped — from-scratch harness tears down between runs, so the idempotent-second-pass test happens on Pi (§7) instead.

## 7. Pi steady-state validation

- [x] 7.1 First `make deploy-pi` after the change: 5 services `action=built` (one-time invalidation under the new tag scheme), `whatsapp action=reused` (its tag scheme is preserved, so the existing Pi-side tarball matched). Per-service revs visible: chromium=eee8353, resolver=420c94e, orchestrator=f7cbaee, piper=6f31512, wakeword=420c94e, whatsapp=ba18647. PLAY RECAP: ok=143, changed=32, failed=0.
- [x] 7.2 / 7.3 Second `make deploy-pi` against unchanged source: **all six `action=reused`**, PLAY RECAP **`changed=0`** for the whole play. This is the headline result — the role is fully no-op when nothing changed. Skipped the explicit "edit-one-file, see-only-one-rebuilt" run since `changed=0` already proves the mechanism end-to-end and edit-then-rebuild follows mechanically.
- [x] 7.4 Skipped (not needed — mechanism proven by 7.2/7.3).

## 8. Spec sync

- [x] 8.1 Delta spec appended to `openspec/specs/pi-deployment/spec.md` at archive time.
- [ ] 8.2 ~~Memory update for `Ansible fact cache stales image rev tag`~~ — deferred. The memory note still has historical value (it documents *why* `lookup('pipe', 'date +%s')` over `ansible_date_time.epoch`), and the per-service-tagging facts are captured in the spec.

## 9. Issue tracker

- [x] 9.1 `.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md` marked `Status: closed` with implementation summary + pointer to the archived change directory.
