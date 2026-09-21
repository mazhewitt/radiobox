# A failed VM leg can leave `/etc/radiobox/wakeword.env` in fixture mode, so the next `test-vm` fails at the probes

Status: needs-info (filed 2026-09-13) — which of the three env-swap sites leaked is not yet established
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
