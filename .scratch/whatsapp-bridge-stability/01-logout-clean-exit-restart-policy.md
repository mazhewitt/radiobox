# Bridge dies on logout (clean rc 0); restart policy should distinguish paired vs unpaired

Status: needs-info (re-triaged 2026-09-13) — code deployed and verified 2026-08-02; the live validation needs a real logout, and none has happened in 90 days of Loki (no `exec-condition` skip, no `logged out`, no pairing flag). Nothing to do until it does; the memory `whatsapp-bridge-unpaired-vs-down` is the runbook when it does.
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod — verify-pi failure)

## Symptom

`verify-pi` failed: `radiobox-whatsapp.service` was `inactive/dead`
(`ActiveState=inactive`, `SubState=dead`, `Result=success`,
`ExecMainStatus=0`, `NRestarts=0`). Dead since a clean exit ~15 min into a run;
stayed dead until the next deploy.

## Root cause (two layers)

1. **Why it exited:** the whatsmeow bridge is a long-running WhatsApp Web
   session that returns cleanly (rc 0) when the session ends. The store on the
   Pi has **0 device rows** (`SELECT count(*) FROM whatsmeow_device` = 0), i.e.
   the linked device was **logged out** — the session was invalidated
   server-side (phone offline too long / manual unlink / WhatsApp re-verify).
2. **Why it stayed dead:** `Restart=on-failure` does not restart a rc-0 exit,
   so a clean exit left the unit dead with `NRestarts=0`.

## Fix already landed (commit e5020f7)

`radiobox-whatsapp.container.j2`: `Restart=on-failure` → `Restart=always`,
mirroring the `radiobox-gluetun` precedent, plus a verification assertion that
the unit renders `Restart=always`. `verify-pi` is green again.

## What the quick fix does NOT solve — the reason this ticket exists

`Restart=always` is correct for a **paired** bridge that hits a recoverable
exit (stream-replaced, transient give-up). It is a poor fit for the **dominant
observed failure mode (logout)**:

- A logged-out bridge cannot be healed by restarting — re-pairing needs a human
  QR scan. `Restart=always` converts "dead" into "perpetually offering QR /
  churning", which does not restore function and adds log noise (shipped to
  Loki).
- The restart-storm guard (10 restarts / 300s) does **not** cap this: each
  unpaired process life is minutes long (QR sequence ~2–3 min), so it never
  hits 10-in-300s and never settles to `failed`. It just churns indefinitely.
- **Measured (2026-07-08):** 85 QR pairing channels opened in 48h — a fresh
  `pair-device` handshake against WhatsApp every ~5 min, around the clock,
  while logged out. Note: a suspected WhatsApp link-throttle from this churn
  was **falsified** during re-pair (pairing succeeded mid-churn; the phone
  error was a stale rendered QR — see issue 02). So the confirmed cost is log
  noise + pointless server handshakes, not an observed account penalty.

So the restart policy should be **conditional on paired-state**:

- **Paired** (store has a device row): `Restart=always` — self-heal recoverable
  drops. Keep current behaviour.
- **Unpaired**: do NOT auto-restart into a pointless QR loop. Either idle
  quietly, or settle to `failed` and rely on issue 03's alert to prompt a
  human re-pair. The deliberate pairing flow (issue 02) must still be able to
  start it on demand.

## Candidate implementations (decide in triage)

- `ExecCondition=` script that reads the store and permits normal (re)start
  only when a device row exists; the pairing path passes an override
  (env/flag/drop-in) to start into QR mode intentionally.
- Or keep `Restart=always` but patch the bridge so an **unpaired** bridge idles
  after the QR window instead of endlessly re-emitting (couples to issue 02's
  dead-end).
- Whichever we pick, keep the `Restart=always` regression assertion but extend
  the verify story per issue 03 (active ≠ functional).

## Files

- `deploy/ansible/roles/quadlet_install/templates/radiobox-whatsapp.container.j2`
- `deploy/ansible/roles/verification/tasks/main.yml` (restart-policy assertion)

## Comments

**2026-07-21 (mazda, triage decision):** Implementation decided —
**`ExecCondition=` store-check script**. A script reads the whatsmeow store
and permits normal (re)start only when a device row exists; unpaired → the
unit declines to start and settles quietly (no QR churn). The pairing path
(issue 02) passes an explicit override (e.g. `RADIOBOX_WA_PAIR_MODE=1` via
env/drop-in) to intentionally start into QR mode. Keep `Restart=always` and
its regression assertion. Consequence noted for issue 03: an unpaired bridge
is fully down (no live endpoint), so unpaired-vs-down signalling must come
from the store / structured logout event, not an always-on health surface.
Offline test surface: rendered-unit assertion + store-fixture test of the
check script; live logged-out validation on the Pi before close.

**2026-07-21 (implementation):** Landed the decided design. New
`deploy/ansible/roles/env_rendering/files/radiobox-whatsapp-paired-check.sh`
(installed to `/etc/radiobox/`, mode 0755, via a new task in
`env_rendering/tasks/main.yml`) probes the store with a transient
`podman run --rm -v radiobox-whatsapp-data:/store <image> sqlite3
/store/whatsapp.db 'SELECT count(*) FROM whatsmeow_device;'` — confirmed
`whatsapp.db` (not `messages.db`, which only holds chats) is the whatsmeow
auth/session store via `deploy/whatsapp/Containerfile`'s own comment ("the
bridge writes ./store/whatsapp.db (auth) and ./store/messages.db (chats)").
Exit 0 (permit) on a positive device count OR on any probe error
(podman/image/table missing — fail-open by design); exit 1 (decline) only on
a confirmed 0. Wired as `radiobox-whatsapp.container.j2`'s
`ExecCondition={{ radiobox_env_dir }}/radiobox-whatsapp-paired-check.sh
localhost/radiobox-whatsapp:{{ whatsapp_image_tag }}` (image tag baked in at
render time since ExecCondition= runs a static script, not a template).
Override mechanism: a tmpfs flag at `/run/radiobox-whatsapp.pairing` — the
check permits unconditionally without touching podman when it's present.
`deploy/scripts/whatsapp-pair.sh` (issue 02) now creates that flag over its
existing ssh channel before restarting and removes it in a `trap ... EXIT`
so cleanup happens on both the success and the exit-3 (no-QR) paths —
resolves the COUPLING note issue 02 left for this change. Verification:
new assertion in `roles/verification/tasks/main.yml` right after the
existing `Restart=always` check, asserting `systemctl show radiobox-whatsapp
-p ExecCondition --value` is non-empty. Tests (all TDD red→green, part of
`make test-local`): new `deploy/_lib/tests/test_whatsapp_paired_check.py` (7
tests, faked `podman` on PATH — positive/zero device count, flag-present
short-circuit, podman-failure fail-open, no-image-arg fail-open, log-message
assertions); `deploy/_lib/tests/test_whatsapp_pair.py` gained 2 ordering
tests (flag created before restart + removed after success; removed even on
the exit-3 no-QR path). `make test-local` green (128 tests). Not done: real
logged-out validation on the Pi (the acceptance criterion this issue's
Status still flags as open) — that needs a live host and was out of scope
for this change (no deploy/ssh to real hosts).

**2026-07-21 (scratch-loop iteration 5, round 2 — critic fixes + semantics
verified):** Corrections to the entry above after adversarial review:

- CRITICAL FIX: the probe now uses `podman run --entrypoint sqlite3 ...` —
  without it the args were argv to the bridge binary (image has
  `ENTRYPOINT ["/usr/local/bin/whatsapp-bridge"]`) and sqlite3 never ran.
  Tests now assert the podman argv (--entrypoint, volume mount, query), not
  just canned output.
- Flag lifecycle changed: on pairing SUCCESS the flag now STAYS (covers the
  human-scan window and any restart during it); the check script self-expires
  a flag older than 15 min (`WHATSAPP_PAIRING_FLAG_TTL_MIN`). The no-QR
  failure path still removes it immediately.
- `whatsapp-pair.sh` runs `systemctl reset-failed` before flagging —
  belt-and-braces against any start-limit residue.
- Verification also asserts the check script exists on the host (guards the
  partial-tag deploy where the unit references an uninstalled script).

SEMANTICS VERIFIED EMPIRICALLY (Fusion VM, systemd 257, throwaway unit —
same trixie generation as the Pi): (a) a fresh `start` with declining
ExecCondition → "Skipped due to 'exec-condition'", unit inactive/dead,
Result=success, NO restart churn, NO StartLimit consumption; (b) the prod
failure shape — running service exits cleanly, Restart=always schedules a
restart, condition declines → exactly ONE skip event, then quiet
inactive/dead (NRestarts back to 0), no 1s-interval churn, no
start-limit-hit wedge; (c) with the flag present the unit runs and
Restart=always self-heals normally (NRestarts=1 observed); (d)
`systemctl show -p ExecCondition --value` returns a non-empty
`{ path=... ; argv[]=... }` blob, so the non-empty verify assertion is
format-correct. The design's quiet-idle goal is confirmed at the systemd
level; only the on-Pi store/podman leg of the check remains to validate
live. Tests final: 21/21 across both whatsapp test files; make test-local
green (133 deploy tests).

Operator note: while unpaired, a bare `systemctl restart radiobox-whatsapp`
(outside `make pair-whatsapp-*`) returns success but is skipped — by design
(no churn); use the pair target to actually pair.
