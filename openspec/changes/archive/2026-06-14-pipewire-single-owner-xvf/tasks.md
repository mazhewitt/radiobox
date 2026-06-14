## 1. Mask the host-session PipeWire (primary fix — D1/D2/D3)

- [x] 1.1 In `roles/xvf3800_init`, add a task block (gated on the existing `_xvf3800_present` fact) that creates `/home/{{ svc_user }}/.config/systemd/user/` if absent, owned by the service user.
- [x] 1.2 Create mask symlinks (`state: link`, `force: true`, owner = service user) for `pipewire.service`, `pipewire-pulse.service`, `wireplumber.service`, `pipewire.socket`, `pipewire-pulse.socket`, each → `/dev/null`. Register a `changed` result.
- [x] 1.3 Add a best-effort stop of any live host-session instance for immediate effect (`loginctl terminate-user <svc_user>` or `systemctl --user stop ...`, `failed_when: false`, `changed_when: false`) — only needed when a session is currently running.
- [x] 1.4 Resolve the service-user variable: reuse an existing inventory var if one exists (e.g. `ansible_user`/a deploy var) rather than hard-coding `mazhewitt`; default sensibly for Pi hosts. Confirm it is the UID-1000 console user that spawns the host PipeWire.
- [x] 1.5 Confirm gating: the block must not run on XVF-absent hosts (dev VM). Re-run logic must report no-change on a second pass (idempotent).

## 2. Deploy-time verification (D5)

- [x] 2.1 In `roles/verification`, add a Pi-gated check that asserts `systemctl --user is-enabled` reports `masked` for the five host-session PipeWire units for the service user.
- [x] 2.2 Add a check that `fuser`/`lsof` on `/dev/snd/controlC2` shows no service-user-owned (UID 1000) holder — only the container PipeWire. Fail loudly (`failed_when`) and surface the contending PID/command on violation.
- [x] 2.3 Wire both checks into the `verify.yml` flow so `make test-all` / the Pi verify run exercises them.

## 3. udev self-heal on re-enumeration (defence-in-depth — D4, may split out)

- [x] 3.1 **Decision (2026-06-14): DEFER.** Resolving this requires restarting `radiobox-pipewire` on the live Pi and observing whether `piper /speak` hangs — a destabilizing test on a box whose audio was just restored. Live evidence (design Context) already shows producers hung after an engine restart, so a udev engine-restart rule that doesn't also re-sync producers risks being net-negative. Not run unprompted. → Split per 3.4.
- [ ] 3.2 ~~Extend `85-radiobox-xvf3800.rules` with the `ACTION=="add"` engine-restart rule~~ → **moved to `.scratch/xvf-udev-self-heal-producer-resync/`** (blocked on 3.1 live measurement).
- [ ] 3.3 ~~Add the `udevadm control --reload` + trigger handler~~ → **moved to the same follow-up.**
- [x] 3.4 **Split executed.** Created `.scratch/xvf-udev-self-heal-producer-resync/README.md` (status `needs-info`) carrying the deferred D4 work; shipping groups 1–2 + 4 (the proven fix does not depend on D4). Parent `speaker-zones` re-enumeration scenario is partially-satisfied until the follow-up lands (masking removes the contention cause; a contention-free re-enum wedge is not yet auto-healed).

## 4. Documentation & spec sync

- [x] 4.1 Documented the single-owner masking in `roles/xvf3800_init/README.md` (new "Single-owner enforcement" section: root cause, the symlink-mask mechanism incl. why `.socket` units, the no-`terminate-user` note, rollback = unmask + reboot, and the D4-deferred note).
- [x] 4.2 New var `xvf3800_init_masked_pipewire_units` recorded in `group_vars/pi.yml` with a comment pointing at this change; `xvf3800_init_service_user` (default `ansible_user`) documented in the role defaults. No per-host `host_vars` override needed.
- [x] 4.3 **Done (2026-06-14).** `openspec archive` folded the deltas into the `pi-deployment` (+2) and `speaker-zones` (+1) main specs; the original `.scratch/pipewire-wedges-on-xvf-usb-reenumeration/` issue marked `resolved` (promoted).

## 5. Verification & rollout

- [x] 5.1 **Decision: `make test-all` suffices — `test-from-scratch-deployment` NOT required.** Per the CLAUDE.md policy (which overrides the broader Makefile help text), from-scratch is only for structural bootstrap changes to `update.yml` or adding/removing/renaming a Quadlet `.container`/`.network`/`.volume`. This change adds idempotent tasks to an existing role (`xvf3800_init`, already run by `update.yml` every deploy) + verification asserts + a value-only `group_vars` var. The one borderline element — a udev-rule edit (D4) — was deferred, so there is **no** package/user/udev/ALSA/module/Quadlet change here. `update.yml` re-applies these every deploy → `make test-all`. (Final proof is still a Pi deploy: the VM is XVF-less and only exercises the short-circuit.)
- [x] 5.2 No code files changed (only `deploy/ansible/**` YAML + specs/docs), so `make test-local` is unaffected by definition; YAML + `ansible-playbook --syntax-check` on `update.yml` and `verify.yml` pass. The dev-VM `make test-all` (which only proves the XVF-absent short-circuit) is superseded by the live Pi run below; remains available to the user but not blocking.
- [x] 5.3 **Done — live (2026-06-14).** `make update-pi`: `failed=0`; the mask tasks reported `ok` (idempotent — symlinks already correct from the live fix), so the UID-resolve + stop tasks correctly `skipped`. `make verify-pi`: `failed=0` incl. both new checks green ("units masked for the service user" ×5, "no service-user process holds the XVF audio devices") and `piper /speak` 2xx.
- [x] 5.4 **Done — reboot survived (2026-06-14).** User power-cycled the Pi; post-reboot `make verify-pi` green (`failed=0`): both single-owner checks pass — host-session PipeWire still `masked`, container is sole holder of the XVF — and `piper /speak` 2xx. This is the durability proof: the original reboot-silence failure no longer recurs.
- [~] 5.5 **Declined by user (won't-do).** Physical XVF replug not performed. Masking already guarantees no host daemon seizes the card on re-enumeration; the residual *contention-free* self-heal is the deferred D4 → `.scratch/xvf-udev-self-heal-producer-resync/`. No further action in this change.
