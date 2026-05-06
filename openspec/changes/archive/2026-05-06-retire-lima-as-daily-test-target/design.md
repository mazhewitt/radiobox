## Context

The current `make test-all` runs three stages: local → Lima → UTM. The Lima stage is disposable and harness-owned; UTM is developer-managed and never re-bootstrapped. The original justification for Lima — `audio.device: coreaudio` passthrough that multipass could not provide, plus a laptop-local Linux target separate from the Mac Studio — is no longer load-bearing because:

1. Real audio is now reserved for UTM (`real microphone/speaker validation is reserved for UTM`).
2. BBC browser tests on Lima are skipped (`RADIOBOX_SKIP_BBC_BROWSER_TESTS=1`) because cold Lima trips BBC anti-scrape.
3. Phase 3 container migration (Slices 5/6) is complete; the Quadlet/Podman/Ansible surface is stable.
4. Empirically Lima has not caught a regression that local + UTM would have missed.

What Lima still validates uniquely is **fresh-bootstrap correctness**: applying `bootstrap.yml` to a clean Debian image and watching the Quadlet stack come up. UTM never re-bootstraps, so it cannot catch provisioning-only bugs.

Stakeholders: solo developer (laptop dev loop, pre-merge gate). No CI, no team-wide blast radius.

## Goals / Non-Goals

**Goals:**

- Make the daily inner loop `make test-local` only — no VM contact unless the developer asks for it.
- Make `make test-all` the honest pre-merge regression: local + UTM (real audio, real BBC, real wake-word).
- Preserve fresh-bootstrap validation behind a single explicit target invoked when ansible/Quadlet/bootstrap files change.
- Reduce surface area of the harness: drop iteration knobs, audio passthrough, env-override indirection.

**Non-Goals:**

- Adding CI for any of these targets (continues to be deferred per existing test-harness spec).
- Changing what is tested at each tier — only where it runs.
- Replacing Lima with another VM technology (UTM snapshots, scratch containers, etc.). Lima's from-scratch role stays on Lima for now.
- Pi hardware-parity automation (still future work).
- Touching the Mac Studio production VM lifecycle.

## Decisions

### D1: `make test-all` = local + UTM (Lima removed from default flow)

**Choice:** The default regression command runs `make test-local` and the UTM e2e fixture scripts. No Lima invocation, no Lima preconditions.

**Rationale:** UTM is already the source of truth for the things that matter at integration time (audio, wake-word, BBC playback, VPN). Including Lima in the default run added time and preconditions without catching unique bugs. Removing it makes `test-all` honest about what it validates.

**Alternatives considered:**

- *Keep Lima as an optional middle stage gated by a flag.* Rejected: the flag would never get used, leaving dead code and dead docs.
- *Replace Lima with a disposable UTM snapshot per run.* Rejected: inverts the "UTM is developer-managed, never lifecycle-managed by the harness" contract; large change for a use case (fresh bootstrap) that is rare.

### D2: New target `make test-from-scratch-deployment`

**Choice:** Add a single explicit target that creates a disposable Lima instance, applies `bootstrap.yml`, runs the existing `verification` ansible role, and tears the instance down. Null audio only. No service-archive rebuild knobs.

**Rationale:** Fresh-bootstrap validation is the one thing UTM cannot do. Keeping it accessible behind a named target preserves the value without dragging it into every run. The trigger is documented (changes under `deploy/ansible/**`, `deploy/vm/bootstrap_lima_vm.py`, or Quadlet units), not enforced — solo project, low blast radius, documentation suffices.

**Alternatives considered:**

- *Run from-scratch on every PR via a git hook.* Rejected: too slow, would push developers to bypass.
- *Run from-scratch only on a dedicated CI job.* Rejected: no CI exists, and adding one is out of scope per the existing test-harness "CI deferred" requirement.

### D3: Retire iteration knobs and warm-Lima patterns

**Choice:** Remove `make test-iter`, `make test-lima`, `LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`, `LIMA_AUDIO_DEVICE`, and the `test-iter` rebuild plumbing in `deploy/_lib/`.

**Rationale:** These existed only because Lima was in the inner loop. With Lima removed from `test-all`, none have a remaining use case. The from-scratch target runs once, fresh, with fixed defaults — no knobs needed.

**Trade-off:** developers who want a quick "does the resolver image still build" check on Lima lose that path. They can either run `cd resolver && npm run build` directly or escalate to UTM. Acceptable given that it has not been catching bugs.

### D4: Strip audio passthrough from `bootstrap_lima_vm.py`

**Choice:** Lima becomes null-audio only. Drop `LIMA_AUDIO_DEVICE`, the `/dev/snd` provisioning, the `audio` group plumbing, and any qemu/vz audio branching that remains.

**Rationale:** The from-scratch target never plays audio. UTM is the only place audio is exercised, and UTM has its own audio configuration outside the Lima bootstrap path.

**Effect:** `bootstrap_lima_vm.py` and `deploy/vm/setup.sh` shrink; the `audio: coreaudio` decision in `DESIGN.md` becomes historical context.

### D5: First-class UTM inventory; rename shared inventory

**Choice:** Replace the `RADIOBOX_LIMA_SSH_HOST/PORT/USER` env-override path in `deploy/deploy-utm.sh` with a real `radiobox-utm` (or `radiobox-vm`) inventory entry. Rename `radiobox-lima.yml` to `radiobox-vm.yml` for shared config; small Lima/UTM-specific overrides go in their own files where needed.

**Rationale:** The env-override pattern existed because UTM was bolted onto a Lima-shaped harness. Once Lima is demoted, that hack outlives its purpose. Naming the inventory after its actual role (a VM target) instead of a specific VM technology removes the "Lima the historical reason" cognitive tax.

**Alternatives considered:**

- *Keep the inventory name `radiobox-lima.yml` and accept the misnomer.* Rejected: every new contributor (including future-me) wastes time understanding why UTM uses a Lima file.

### D6: Move resolver Tier 1 RSS live tests to UTM stage (or wherever a resolver runs)

**Choice:** `resolver/tests/integration/podcast.integration.test.ts` (Tier 1 RSS, no VPN) currently runs in the Lima stage. It moves into the UTM stage, alongside the other live integration scripts. It does not need a VM at all — only network and a reachable resolver — so it could equally run from the laptop against any reachable resolver, but consolidating in the UTM stage keeps the pipeline shape simple.

**Rationale:** Tier 1 RSS does not need VPN, but it does need a running resolver. The UTM resolver is already running and reachable in the UTM stage, so the test can piggyback there with no infra changes.

## Risks / Trade-offs

- **Risk:** A bootstrap/Quadlet regression lands without anyone invoking `test-from-scratch-deployment`, reaches UTM, and silently breaks fresh installs (UTM never re-bootstraps).
  → **Mitigation:** Document the trigger explicitly in `deploy/TESTING.md`. Add a note in `CLAUDE.md` for changes under `deploy/ansible/**`, `deploy/vm/bootstrap_lima_vm.py`, or Quadlet unit files. Failure mode is recoverable (re-bootstrap UTM or a fresh VM) — not a deployed-user incident, since there are no production users yet.

- **Risk:** Developers run `make test-all` without UTM up / VPN connected, get a precondition failure, and lose flow.
  → **Mitigation:** Already the existing UTM-stage contract. The precondition message already exists per the current spec ("Missing UTM preconditions fail clearly"). Removing Lima just makes it the *first* thing that can fail-fast instead of a late stage.

- **Risk:** Renaming the inventory file breaks any out-of-tree scripts or developer aliases that reference `radiobox-lima.yml`.
  → **Mitigation:** Solo project, no external consumers. Search the repo before rename; update all references in one pass. No backward-compat shim per the standing "no backward-compat pre-production" rule.

- **Trade-off:** `bootstrap_lima_vm.py` loses the audio passthrough capability. Re-introducing it later costs more than keeping it. Acceptable — there is no remaining use case, and `git log` preserves the recipe if it is ever needed again.

- **Trade-off:** The from-scratch target runs less often than the Lima stage did, so bootstrap regressions surface later (manual invocation vs. every `test-all`). Acceptable given empirical history (zero unique catches).

## Migration Plan

1. Land the new `make test-from-scratch-deployment` target alongside the old Lima stage so the from-scratch path can be validated in isolation.
2. Move resolver Tier 1 RSS live test invocation from the Lima stage into the UTM stage.
3. Rewrite `make test-all` to drop the Lima stage; remove `make test-iter` and `make test-lima`.
4. Strip Lima audio passthrough from `bootstrap_lima_vm.py` and `deploy/vm/setup.sh`. Drop the audio knobs.
5. Replace `RADIOBOX_LIMA_SSH_*` env-override in `deploy/deploy-utm.sh` with a real UTM inventory; rename the shared inventory file.
6. Update `deploy/TESTING.md`, `TEST_STRATEGY.md`, `README.md`, and `DESIGN.md` (the audio-passthrough resolution paragraph).
7. Run `make test-from-scratch-deployment` once end-to-end, then `make test-all` end-to-end with UTM up. Both green = ready to archive.

No rollback path is needed. If something breaks, fix forward — pre-production, no users.

## Open Questions

- Should the shared inventory be renamed `radiobox-vm` (technology-neutral) or kept as `radiobox-lima` plus a new `radiobox-utm` (asymmetric naming, but smaller diff)? Default is `radiobox-vm`; revisit during implementation if the rename touches more files than expected.
- Should the from-scratch target also exercise `update.yml` after `bootstrap.yml`, to validate the upgrade path on a fresh install? Probably yes — captured as a task — but worth confirming the current verification role already covers post-update health.
