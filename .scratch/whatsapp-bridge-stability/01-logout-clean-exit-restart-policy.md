# Bridge dies on logout (clean rc 0); restart policy should distinguish paired vs unpaired

Status: needs-triage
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
