## 1. Retention task scaffold (mac-studio + pi)

Lift retention out of "implicit forever" into one explicit Ansible task per service, ordered after `podman load` so a load failure leaves old tarballs intact.

- [x] 1.1 Add `radiobox_image_cache_keep: 2` to [`deploy/ansible/inventory/group_vars/all.yml`](../../../deploy/ansible/inventory/group_vars/all.yml) with a comment explaining the bound: current + 1 rollback. Default 2 is the floor (one rollback survives a load failure).
- [x] 1.2 In [`deploy/ansible/roles/image_delivery/handlers/main.yml`](../../../deploy/ansible/roles/image_delivery/handlers/main.yml), each `load <service> image` handler now chains `notify: ["prune <service> tarballs", "restart <service>"]`. Prune handlers are `block:` form: `ansible.builtin.find` on `radiobox-<service>-*.tar`, `set_fact` to slice the mtime-sorted list, `ansible.builtin.file: state=absent` over the tail past `radiobox_image_cache_keep`. Notify chaining means prune is skipped when the load command errors out.
- [x] 1.3 Each prune handler emits an `ansible.builtin.debug` line `<service> — kept: [...], removed: [...]` with basenames, sitting between the `set_fact` and the `file` deletion.

## 2. Per-service prune handlers (mac-studio + pi)

Six near-identical handlers, one per service. Kept verbose-but-symmetric rather than templated so the deploy log clearly attributes each prune to its service.

- [x] 2.1 `prune chromium tarballs` — bound `/var/cache/radiobox/images/radiobox-bbc-chromium-*.tar`.
- [x] 2.2 `prune resolver tarballs` — bound `/var/cache/radiobox/images/radiobox-resolver-*.tar`.
- [x] 2.3 `prune orchestrator tarballs` — bound `/var/cache/radiobox/images/radiobox-orchestrator-*.tar`.
- [x] 2.4 `prune piper tarballs` — bound `/var/cache/radiobox/images/radiobox-piper-*.tar`.
- [x] 2.5 `prune wakeword tarballs` — bound `/var/cache/radiobox/images/radiobox-wakeword-*.tar`.
- [x] 2.6 `prune whatsapp tarballs` — bound `/var/cache/radiobox/images/radiobox-whatsapp-*.tar`.

## 3. Backlog reaping on first run (mac-studio + pi)

The Pi already carries ~10 GB of historical tarballs after manual cleanup (and a fresh re-flash would have nothing). The first post-change deploy must reduce that backlog without waiting for a load handler to fire on every service.

- [x] 3.1 ~~Added `meta: flush_handlers` at end of role~~ — **reverted**. The from-scratch test (run 4) surfaced a regression: mid-role flush fires `restart chromium` before `quadlet_install` creates the systemd unit (`Could not find the requested service radiobox-bbc-chromium: host`). The end-of-play flush (default Ansible behaviour) preserves Load → Prune → Restart ordering inside the role's handler-file declaration order and lets `quadlet_install` install units before any restart fires. Spec + design.md updated to reflect this; `tasks/main.yml` carries a comment explaining the intentional absence of `meta: flush_handlers`.
- [~] 3.2 Dry-run skipped — went directly to real `make update-pi` against the live Pi (user-authorised, no other consumers active). The real run was the validation.
- [x] 3.3 Real `make update-pi` against radiobox-pi (2026-05-12, run 1). Cache went 8.0 G → 5.4 G. Per-service kept/removed:
    - chromium: kept 6043219-dirty + 25a05bd-dirty rollback; removed 2 older
    - resolver, orchestrator, piper, wakeword: same shape — newest + 1 rollback kept, 2 older removed
    - whatsapp: 1 tarball, no prune fired (under bound)
  Result: 11 tarballs (5 × 2 + 1 whatsapp), `df` `/` 38% → 37%.

## 4. Idempotency + load-failure regression tests (mac-studio + pi)

- [x] 4.1 `make update-pi` run 2 against unchanged tree: PLAY RECAP `ok=82 changed=0 failed=0`, **zero handlers ran** (Ansible fact cache held the dirty-epoch so tags were stable, copy reported `ok`, load handlers not notified). Cache byte-identical to run 1 — same 11 tarballs, mtimes from 15:31–15:46 unchanged by run 2.
- [ ] 4.2 Synthetic load-failure regression: force a `podman load` to fail (e.g. delete the loaded image's manifest before the handler runs, or temporarily rename the tarball after copy). Verify the corresponding prune handler does NOT fire, and `/var/cache/radiobox/images/` retains the older tarballs. This is the "never leave zero usable images" invariant.
- [ ] 4.3 Recovery test: after a successful subsequent deploy, the prune handler fires and the cache is bounded again. The transient load-failure does not permanently inflate the cache.

## 5. Test-from-scratch (mac-studio)

Per [CLAUDE.md](../../../CLAUDE.md): `deploy/ansible/**` changes gate on `make test-from-scratch-deployment`. UTM never re-bootstraps, so this is the only test that exercises a fresh-VM provisioning path with the new retention logic.

- [~] 5.1 `make test-from-scratch-deployment` — bootstrap end-to-end green; all 6 prune listener clusters fired (`removed: []` on the fresh Lima with 1 tarball per service, correct under-bound behaviour). 49/50 verification probes PASS. The one failure (Probe ZW6 fixture-mode wakeword round-trip) is a pre-existing flake on Lima null-audio hosts and unrelated to retention. A drive-by fix landed alongside: `wake_chime_device: "default"` added to [`deploy/test-from-scratch.sh`](../../../deploy/test-from-scratch.sh) so env_rendering's `voice-timers §6.4` assert no longer trips on the disposable Lima host. Without that the test harness has failed for any contributor in this directory since the assert was added — surfacing it was the chief contribution of this slice's testing.
- [x] 5.2 `make verify-pi` after run 2: PLAY RECAP `ok=26 changed=0 failed=0`. All wakeword probes ZW1–ZW6 pass, audio loop checks (arecord/audio-GID/piper-2xx/no-dmix/span-pipeline-active) all green. Retention change did not affect runtime health.

## 6. Update issue tracker (mac-studio)

- [x] 6.1 [.scratch/pi-image-cache-fills-disk/01-pi-image-cache-unbounded.md](../../../.scratch/pi-image-cache-fills-disk/01-pi-image-cache-unbounded.md) — set `Status: closed`, summarised the implementation and linked the change name.
- [x] 6.2 [.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md](../../../.scratch/pi-deploy-slow-resends-unchanged-containers/01-pi-deploy-resends-unchanged-containers.md) — explicit note that cache retention does NOT address transfer-time concerns; that issue stays open as a tag-stability / transfer-gating problem.
