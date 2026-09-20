# `make verify-pi` wipes the Pi's on-box journal and restarts prod units

Status: done (implemented 2026-09-20; Probe J / fixture-probe opt-in gating still needs a human decision — verify-pi remains invasive, now labelled) — original loop scope: (1) replace rotate+vacuum with a `--show-cursor` / `--after-cursor` pair in the three e2e scripts named below, no deletion; (2) say "invasive" in the `verify-pi` Makefile help text. Test surface: the deploy-lib tests over `deploy/satellite/tests/*.sh` (text assertions, precedent `test_forcestop_units.py`). NOT in scope without a human decision: gating Probe J / the fixture wake probe behind an opt-in flag — that changes what `verify-pi` proves after a deploy.
Reported: 2026-09-04
Reporter: agent (observed during a routine "are all services up" check)

## Symptom

After running `make verify-pi` against prod at 15:41 on 2026-09-04, the Pi's
journal directory held only two fresh files created at 15:42:01 and
`journalctl --list-boots` reported a single boot whose FIRST ENTRY was
15:42:01 — 34 days of on-box journal (uptime 34d) were gone. Loki on the NAS
still has the shipped copy, so nothing is lost off-box, but on-box forensics
collapsed to "minutes" exactly as the prune-images comment warns.

## Root cause

`deploy/satellite/verify.sh` is invoked by the verification role
(`roles/verification/tasks/main.yml` ~line 299) and is not read-only:

- line ~643 (Probe J): `systemctl reset-failed ...; systemctl restart radiobox-gluetun`
  — bounces gluetun, bbc-netns, chromium, resolver and both relays on prod.
- lines ~970-972 (fixture wake probe): `journalctl --rotate` then
  `journalctl --vacuum-time=1s` then `systemctl restart radiobox-wakeword`
  — the vacuum deletes EVERY archived journal file on the host, not just the
  wakeword unit's lines. The intent is clearly "make `--since '60 seconds ago'`
  start clean", which the vacuum is a sledgehammer for.
- the wakeword restart in fixture mode overlapped an XVF3800 re-enumeration
  (udev replug at 15:42:24/15:42:38) and produced ~37k PortAudio xrun error
  lines in one minute before the trap restored `wakeword.env` and the unit
  came back healthy at 15:43:29 (`RADIOBOX_WAKE_INPUT=alsa` confirmed).

Same rotate+vacuum pair also lives in
`deploy/satellite/tests/wakeword-fixture-e2e.sh`,
`wakeword-stop-fixture-e2e.sh` and `wake-stop-live-e2e.sh`.

## Suggested fix

- Replace rotate+vacuum with a cursor: `journalctl -u radiobox-wakeword.service --show-cursor -n0`
  before the restart, then `--after-cursor=<c>` in the poll loop. No deletion.
- Consider gating Probe J (forced gluetun restart) and the fixture wake probe
  behind a flag that `make verify-pi` does NOT set by default, so "verify" is
  a read-only health check on prod and the destructive probes are opt-in
  (`verify-vm` / post-deploy only).
- Mention in the `verify-pi` Makefile help text that it is currently invasive.

## Evidence

- Loki query for `{host=~".*pi.*"}` 15:38–15:43 shows session-1609 (ansible)
  issuing the reset-failed/restart at 15:41:41 and the Stopping/Started chain.
- Pi journal: `Received client request to rotate journal` at 15:42:01,
  `journalctl --list-boots` first entry 15:42:01, `/var/log/journal/<id>/`
  mtime 15:42:01 with only system.journal + user-1000.journal.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done.** Rotate+vacuum
  removed from all FIVE sites (the issue named three; `verify.sh` and
  `wake-search-live-radio-resume-e2e.sh` also had it). Four scripts now capture a
  host-wide cursor before the restart (`journalctl --show-cursor -n0 -o cat | sed
  's/^-- cursor: //p'`) and poll through a `journal_since()` helper
  (`--after-cursor`), which falls back to `--since '60 seconds ago'` when the
  cursor is empty OR unseekable (critic: journald may rotate the file behind the
  cursor during the ~37k-line XVF burst; `--after-cursor=""` errors "Failed to
  seek to cursor" — verified). `wake-search-live-radio-resume-e2e.sh` had no
  journal poll, so the pair was simply deleted. Makefile `verify-pi` help now
  says INVASIVE. Empirical (dev VM, systemd 257): live cursor finds the new line,
  excludes a pre-cursor line, bogus cursor falls back correctly. Tests:
  `deploy/_lib/tests/test_journal_cursor_not_vacuum.py` (6; RED before,
  mutation re-adding one vacuum line RED). `make test-local` EXIT=0 by the
  implementer (pre-hardening); deploy-lib suite re-run after. Still open for a
  human: gating Probe J and the fixture wake probe behind an opt-in flag.
