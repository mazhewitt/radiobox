# WhatsApp bridge stability & self-healing

Status: umbrella (re-triaged 2026-09-13; 03 reopened 2026-11-18) — 01/02 `needs-info` (await a real logout; one happened 2026-11-16, see 03), 03 `needs-triage` (real logout 2026-11-16 unnoticed for two days, spoken notice did not fire, phone-alert idea), 04 **done** (webhook noise gone since 2026-08-08, verified in Loki), 05 fixed with an open pin-placement question (`ready-for-human`).
Reported: 2026-07-08
Reporter: mazda (prod incident — verify-pi failure + failed re-pair)

## Context

`verify-pi` failed on 2026-07-06/07 because `radiobox-whatsapp.service` was
`inactive/dead`. Diagnosis on 2026-07-08 showed the linked WhatsApp device had
been **logged out** (store has 0 device rows), and the bridge had exited
cleanly (`ExecMainStatus=0`). A quick fix landed — `Restart=on-failure` →
`Restart=always` (commit `e5020f7`) — which makes the *unit* come back, and
`verify-pi` is green again.

But trying to actually re-pair the device exposed that "the unit is active"
is **not** the same as "the bridge works", and that the recovery story around
a logged-out bridge is not properly designed. This slug collects the durable
fixes so a logout doesn't turn into a multi-step manual scramble again.

## The core realisation

The dominant failure mode (device logged out) is **not auto-healable** — no
systemd restart policy can re-establish a WhatsApp Web session; that needs a
human QR scan. So "self-healing" here really means three separate things:

1. **Steady-state paired bridge** — recover from recoverable exits
   (stream-replaced, transient give-up). `Restart=always` covers this. ✅ done.
2. **Logged-out bridge** — can't self-heal; must be *detected and surfaced*
   promptly and made *trivially re-pairable*, not left to churn silently. ✗
3. **The re-pair workflow itself** must be deterministic and not racy. ✗

## Issues

- `01-logout-clean-exit-restart-policy.md` — root cause + the `Restart=always`
  tradeoff (self-heals paired drops, but churns/QR-spams when logged out).
  Refinement: gate auto-restart / churn on paired-state.
- `02-pairing-workflow-broken.md` — `whatsapp-pair.sh` uses `systemctl start`
  (no-op when active) not `restart`, and scrapes the QR from the journal; both
  fail against the "QR channel closed but process still alive" dead-end.
- `03-unpaired-vs-down-observability.md` — the `:8092` API is dormant pre-pair,
  so "logged out" and "crashed" both look like connection-refused; the verify
  gate and monitoring can't tell them apart, and nothing alerts on a prolonged
  unpaired state.
- `06-client-outdated-405-silent-death.md` (2026-10-10) is a fourth loss mode:
  **paired** but WhatsApp rejects the baked whatsmeow version (405). The bridge
  stops reconnecting, stays `active` with health 503, and the user hears
  "please try again". Second occurrence after `a5687bde` (June). Fix: refresh
  the version at runtime (self-heal) + a precise spoken error.
- `05-upstream-pin-orphaned-by-history-rewrite.md` — (2026-09-11) upstream
  rewrote history and the pinned commit fell off every branch, so the image
  build's `git clone && git checkout` failed and blocked every deploy behind
  it. Fixed by fetching the pin by SHA; whether to move or vendor the pin is
  still open.

## Current operational state (2026-07-08 ~10:53 CEST)

Bridge on the Pi is **unpaired** and idling in the QR-channel-closed dead-end.
Needs a QR scan once the Jarvis phone is charged. Reliable manual re-pair until
issue 02 is fixed:

```
ssh mazhewitt@radiobox-pi sudo systemctl restart radiobox-whatsapp.service
# then within ~2 min, on the laptop:
make pair-whatsapp-pi        # if it says "No QR", the restart above is the fix
```
