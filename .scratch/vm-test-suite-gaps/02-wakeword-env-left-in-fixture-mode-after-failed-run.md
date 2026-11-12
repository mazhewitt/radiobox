# A failed VM leg can leave `/etc/radiobox/wakeword.env` in fixture mode, so the next `test-vm` fails at the probes

Status: code landed 2026-11-12 (units 1 and 2), VM drill (fixture env then `make test-vm`, expect HEALED) and `make test-all` on the Studio outstanding — was: unit 1 landed 2026-11-12; remaining: unit 2 (VM-only self-heal) — ready-for-agent — was: ready-for-agent (refined 2026-11-11, Maz — **A + B: ship the hardening without the root cause (shared helper, site-specific bak outside /tmp, refuse/assert, named verify pre-check) + VM-only self-heal that re-renders the env loudly**; see "## Refined 2026-11-11") — was: needs-info (filed 2026-09-13) — which of the three env-swap sites leaked is not yet established
Reported: 2026-09-13
Reporter: claude (two consecutive VM legs on 2026-09-13)

## What

Run 1 (`make test-all`, 13:2x–13:38 UTC): every verification probe passed
(ZW2 "wakeword active", ZW3, ZW5, ZW6), the fixture e2e scripts passed, and
the leg failed later in `episode-topic-e2e.sh` leg (c)
(`.scratch/archive/list-turn-outlives-listen-watchdog/01`).

Run 2 (`make test-vm`, 13:39 UTC, nothing deployed in between): probes ZW2,
ZW3 and ZW5 **failed** — `radiobox-wakeword.service` was inactive. On the VM
`/etc/radiobox/wakeword.env` contained the 8-line **fixture-mode** file that
the e2e scripts write (`RADIOBOX_WAKE_INPUT=fixture`,
`RADIOBOX_WAKE_FIXTURE_PATH=/opt/radiobox/fixtures/wake-play-radio4.wav`,
`RADIOBOX_WAKE_CONFIDENCE=0.5` and the "production-realistic threshold in
fixture mode" comment), not the 28-key Ansible-rendered one
(`wake_input: "alsa"` in `group_vars/all.yml`). In fixture mode the unit plays
the fixture once and exits 0 (`Deactivated successfully`, `Restart=on-failure`
so it stays down), which is exactly what ZW2 saw. `systemctl restart` confirmed
it: up for ~5 s, then inactive.

So a run that swaps the env to fixture mode and does not restore it turns the
next run's probes red for a reason unrelated to the code under test.

## The three swap sites

All three snapshot to `/tmp/radiobox-wakeword.env.bak` and restore in an
`EXIT` trap inside a `run_remote_root` shell:

| site | restore | removes bak |
|---|---|---|
| `deploy/satellite/verify.sh` Probe ZW6 (line ~956) | trap | yes (`rm -f`) |
| `deploy/satellite/tests/wakeword-fixture-e2e.sh` (line 58) | trap | ? |
| `deploy/satellite/tests/wakeword-stop-fixture-e2e.sh` (line 119) | trap | ? |

Because they share one bak path, a second site that snapshots while the env is
*already* fixture-mode (i.e. the previous site's trap has not run yet, or ran
and was undone) "restores" fixture mode. Run 2's verify (ZW6) did exactly that
at 13:41 UTC: it backed up the fixture env, ran, and restored the fixture env.

Not yet known: what un-restored the env at the end of run 1. Its three swaps
all printed their success lines. Candidates: the remote trap not firing when
`run_remote_root` is torn down early; a later script in the leg writing the
env; or the trap's `cp` failing silently on a root-owned `/tmp` (the VM's
`/tmp` perms drift — `.scratch/dev-vm-tmp-perms-regress-on-boot/01`).

**Data point (2026-09-13, run 3):** a full green `make test-vm` after `make deploy-vm`
left the env correctly restored (`RADIOBOX_WAKE_INPUT=alsa`, unit active, no bak).
So the leak is not every run — it coincided with the run that failed mid-leg, which
points at a `fail`/exit path rather than the happy path.

## How to proceed

1. Reproduce: after a full `make test-vm`, `sudo diff` the env against a
   fresh Ansible render; then run each swap site alone and diff again.
2. Make every swap site idempotent: refuse to snapshot if the live env is
   already fixture-mode (or snapshot to a site-specific bak name), and have
   `verify.sh` fail loudly with "env is in fixture mode — re-run
   `make deploy-vm`" instead of three unrelated ZW failures.
3. Restore path today: `make deploy-vm` re-renders the env (done 2026-09-13
   to unblock the re-run).

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **A: ship the hardening now, without the root cause.** Whichever exit path leaks, the leak
  becomes harmless and loud.
- **B: also self-heal on the VM.** When a run starts with the env in fixture mode, re-render it
  through Ansible and say so loudly. **On the Pi it only fails, with the named cause;** it never
  self-heals. `verify-pi` stays read-only (memory `verify-pi-is-invasive`).

### Facts checked 2026-11-11 (unchanged since September)

- All three swap sites still snapshot to the same `/tmp/radiobox-wakeword.env.bak`:
  - `deploy/satellite/verify.sh:504-505` (ZW6). This trap does **not** run `reset-failed`.
  - `deploy/satellite/tests/wakeword-fixture-e2e.sh:48-49`
  - `deploy/satellite/tests/wakeword-stop-fixture-e2e.sh:113-114`
- The VM's `/tmp` is the directory whose permissions drift
  (`dev-vm-tmp-perms-regress-on-boot/01`). A silent `cp` failure there is one leak candidate.
- The env is rendered by `deploy/ansible/roles/env_rendering/tasks/main.yml:313` ("Render
  wakeword env file", `wakeword.env.j2`). `update.yml` applies roles with **no tags**, so there is
  no cheap re-render of just the env today.
- The fixture env is recognisable: `RADIOBOX_WAKE_INPUT=fixture`.

### Unit 1 — shared swap helper, refuse/assert, named pre-check (A)

1. Add one helper, e.g. `with_fixture_wakeword_env <site> <fixture-path> <command…>`, in
   `deploy/satellite/tests/_e2e_lib.sh` or `deploy/lib/`. All three sites use it:
   - It snapshots to a **site-specific bak outside `/tmp`**:
     `/var/lib/radiobox/wakeword.env.<site>.bak`. Create the directory root-owned if it's
     missing.
   - It **refuses to snapshot** if the live env already has `RADIOBOX_WAKE_INPUT=fixture`, and
     fails with `✗ wakeword.env is in fixture mode (leaked from an earlier run) — run make deploy-vm`.
   - One `EXIT` trap does all of this:
     - restore, then `reset-failed`, then restart, then remove the bak;
     - then **assert** the restored env is not in fixture mode;
     - a failed `cp` or a failed assert is a loud `✗`, never `|| true`.
2. In `verify.sh`, add a **pre-check before the ZW probes**: if the env is in fixture mode,
   report one named failure (`wakeword.env in fixture mode`) instead of three unrelated ZW
   failures.
3. Tests (shell, under `scripts/tests/` or next to existing deploy-lib tests). Use a temp
   directory standing in for `/etc/radiobox` and `/var/lib/radiobox`, and stub `systemctl`:
   - happy path: swap, restore, original content back, bak removed;
   - refuse when already in fixture mode;
   - restore failure (bak unreadable) makes the run go red;
   - two sites nested: the inner refuses, so the outer's original survives.
   - Mutation checks: dropping the refuse check, and dropping the post-restore assert, each red a
     test.

   Write stubs as exported bash functions, not temp executables (memory
   `macos-fresh-exec-stall-breaks-stub-tests`).

### Unit 2 — VM-only self-heal (B)

1. Add a re-render path for just the env. Use either an `env` tag on the `env_rendering` role in
   `update.yml`, or a tiny playbook that applies only `env_rendering`. Never use a `-c local`
   render (memory `ansible-local-render-poisons-facts-cache`).
2. At the start of the VM stage in `deploy/test-all.sh`, before `verify`:
   - if the VM's env is in fixture mode, re-render it, restart `radiobox-wakeword`, re-check it,
     and print a loud `⚠ HEALED: wakeword.env was left in fixture mode by an earlier run — re-rendered`;
   - also write the heal to a persistent counter or log on the VM, e.g. append a timestamped line
     to `/var/lib/radiobox/fixture-env-heals.log`, so recurrences stay countable and the root
     cause can be chased later;
   - if the re-render doesn't clear fixture mode, go red with the named cause.
3. Gate it on the VM provider/host. The Pi path and `verify-pi` never self-heal; there the
   pre-check from unit 1 just fails.
4. Tests: the decision logic (VM + fixture → heal; Pi + fixture → fail; not fixture → no-op;
   heal fails → red) as a shell test with stubs.

### Acceptance

- `make test-all` on the Studio is green.
- Manual drill on the VM:
  1. Copy a fixture env over `/etc/radiobox/wakeword.env`, then run `make test-vm`.
  2. The run prints `⚠ HEALED`, the log gets a line, and the run goes green.
  3. Repeat with the self-heal disabled (or against `verify` alone): one named
     `wakeword.env in fixture mode` failure, not three ZW reds.
- No `/tmp/radiobox-wakeword.env.bak` path remains in the repo
  (`grep -rn radiobox-wakeword.env.bak deploy` is empty).


## Comments

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

- Shared helper `deploy/lib/wakeword_env.sh`; the three swap sites (verify.sh ZW6, wakeword-fixture-e2e.sh, wakeword-stop-fixture-e2e.sh) use it. Site-specific bak outside /tmp; refuses to snapshot a fixture-mode env; one EXIT trap restores, reset-failed, restarts, removes bak, asserts not fixture mode.
- Critic fixes: ZW6 now surfaces the helper's `✗` lines (stderr captured, not dropped); a bare non-invasive run keeps the spec'd "skipped" pass lines plus one named failure (guard sits below the INVASIVE check, no openspec delta needed); the named check also lives in the Ansible verification role (`Check wakeword.env is not in fixture mode`, read-only, no `when:`, before other wakeword tasks), next to the other wakeword state checks. The verify.sh copy stays.
- Tests: scripts/tests/test_wakeword_fixture_env_swap.sh (18 passes, both mutation checks red); test_verify_invasive_flag.py::WakewordEnvFixturePrecheckTests (test_bare_run_keeps_the_skipped_passes_and_names_the_leak, test_zw6_surfaces_the_helpers_restore_failure); test_verify_state_behaviour_split.py::WakewordEnvFixtureModeStateCheckTests (test_named_check_exists_and_reads_the_fixture_marker, test_named_check_precedes_every_other_wakeword_task).
- Mutation: 5 mutations inside the diff, all red. Gate: make test-local exit 0. `grep -rn radiobox-wakeword.env.bak deploy` empty. Critic findings rebutted: none.
- Deferred / human: VM drill and `make test-all` on the Studio not run; Unit 2 (self-heal) outstanding.

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic) - Unit 2 landed (VM-only self-heal)

- Files: deploy/lib/vm_selfheal.sh, deploy/ansible/render-env.yml (applies only env_rendering over ssh, no -c local), deploy/test-all.sh (helper sourced, test registered in local stage, heal called in run_vm() after preflight, before verify.yml).
- Critic finding 1 fixed: `_wakeword_env_probe` runs `grep -q '^RADIOBOX_WAKE_INPUT=fixture' /etc/radiobox/wakeword.env; echo "wakeprobe rc=$?"`. Only transport rc 0 with `wakeprobe rc=0` is fixture, only `rc=1` is clean; anything else returns 2 with a named red (ssh failed, timed out, or guest answer). Pre-check and post-heal re-check share the probe, so a failed re-check never prints HEALED. A failed wakeword restart is a named red.
- Critic finding 2 fixed: every new external call is time-limited. `selfheal_run_root` uses ssh with ConnectTimeout=10, BatchMode=yes, ServerAliveInterval=5, ServerAliveCountMax=3 under `timeout` (SELFHEAL_SSH_TIMEOUT_S, default 60); the re-render runs under `timeout` (SELFHEAL_RERENDER_TIMEOUT_S, default 600). Exit 124 reports "timed out"; with no timeout/gtimeout binary only ssh's own bounds apply.
- Tests: scripts/tests/test_vm_selfheal_fixture_env.sh, 27 checks (stubs are exported bash functions): pre-probe ssh 255, pre-probe timeout 124, post-heal re-check ssh 255 (no HEALED, no log line), missing env file, restart failure, re-render timeout; `_selfheal_bounded 1 sleep 5` gives rc 124; static check that default steps carry the bounds.
- Mutation: 14 mutations inside the diff, all red (incl. probe-error-is-clean, restart-failure-ignored, drop-host-gate, drop-recheck). Gate: make test-local exit 0. shellcheck clean; `grep -rn radiobox-wakeword.env.bak deploy` empty.
- Critic findings rebutted: none. A failing heal-log append stays a warning after HEALED (env really was healed).
- Deferred / human: VM drill (fixture env over /etc/radiobox/wakeword.env, then `make test-vm`, expect HEALED, a log line and a green run) and `make test-all` on the Studio. Stubs cannot prove the real Ansible re-render or /var/lib/radiobox permissions. I did not run any playbook, the re-render, deploy-vm or test-vm.
