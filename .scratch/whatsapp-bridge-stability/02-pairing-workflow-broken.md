# Re-pair workflow is non-deterministic: start-not-restart + journal-scrape + QR-channel-closed dead-end

Status: needs-info (re-triaged 2026-09-13) — code deployed and verified 2026-08-02; the live validation needs a real logout, and none has happened in 90 days of Loki (no `exec-condition` skip, no `logged out`, no pairing flag). Nothing to do until it does; the memory `whatsapp-bridge-unpaired-vs-down` is the runbook when it does.
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod — could not re-pair after logout)

## Symptom

`make pair-whatsapp-pi` repeatedly fails with:

```
Ensuring radiobox-whatsapp.service is started on mazhewitt@radiobox-pi...
No QR in the last minute. Possible causes: ...
make: *** [pair-whatsapp-pi] Error 3
```

…even when the bridge is healthy and unpaired (i.e. it *should* be pairable).

## Evidence (2026-07-08)

Bridge restarted at 10:48:09 (PID 2445071). It emitted a QR every ~20s from
~10:48 until **10:50:30**, then stopped. At 10:52:49 the process was still
`active running` (same PID, `NRestarts=0`) but had emitted **no QR for ~2 min**
and the store still had **0 devices**. So whatsmeow's QR channel runs a
**finite sequence (~2–3 min) then closes**, and the bridge process **stays
alive** in a dead-end: unpaired, not offering QRs, `:8092` API dormant.

## Evidence (2026-07-08, later) — stale rendered QR fails phone-side

A fourth defect surfaced during the successful re-pair. The script renders a
**snapshot PNG** of one QR payload, but codes rotate every ~20s (first code
valid ~60s). Scanning the PNG after its code rotated out makes the **phone**
show **"Cannot link device right now"** while the bridge logs **nothing** — the
scan is rejected between phone and WhatsApp servers, so from the journal it
looks like no scan ever happened (QR channel just times out). Very misleading:
it reads as an account block, not a stale code.

Confirmed by A/B on the same account, minutes apart: stale-PNG scan → phone
error + silent bridge; fresh `restart` → `make pair-whatsapp-pi` → scan within
~30s of the PNG opening → paired (`connected:true`, 1 device row). This also
**rules out** a WhatsApp link-throttle from the unpaired churn (85 pairing
channels in the prior 48h — see issue 01) as the failure cause: pairing
succeeded mid-churn with a fresh code.

Implication for the fix: the QR-capture retry loop is not enough — the rendered
artifact goes stale in ~20–60s. Either re-render on rotation (poll + refresh
the PNG), or print a loud "scan within 30s" warning, or (better path below)
serve the *current* code from a bridge endpoint at scan time.

## Root cause — three compounding defects in the pair path

1. **`whatsapp-pair.sh` uses `systemctl start`, not `restart`.**
   `start` is a no-op when the unit is already `active`. Once the QR channel
   has closed (process still alive), `start` cannot re-open it — so the script
   can never recover the dead-end above. The script's own error hint even says
   "restart it and retry", but the script itself only ever `start`s.
   (`deploy/scripts/whatsapp-pair.sh:27`)

2. **QR is scraped from `journalctl --since '1 min ago'`.**
   This races (a) the QR-channel closure (no QR in the window → false "No QR"),
   and (b) — after the `Restart=always` change — systemd restart gaps. It also
   depends on DEBUG-level log lines staying in the journal. Fragile by
   construction. (`deploy/scripts/whatsapp-pair.sh:35-38`)

3. **No first-class "enter pairing mode".**
   Pairing is an emergent side effect of "bridge is unpaired and happens to be
   early in a process life". There's no explicit, idempotent operation that
   guarantees a fresh, held-open QR the operator can scan.

## Recommended fix

Minimum (mechanical, ready for agent):

- `whatsapp-pair.sh`: `systemctl restart` (not `start`) so every invocation
  guarantees a fresh QR channel. This alone unblocks re-pairing.
- Add a short retry loop for QR capture (poll up to ~30s after restart for the
  first `2@…` line) instead of a single `sleep 5` + one-shot grep.

Better (worth a small design step — could promote to OpenSpec):

- Expose the current QR via a bridge endpoint (there's already a Radiobox patch
  surface: `deploy/whatsapp/patches/radiobox_*.go`) so capture isn't a journal
  scrape. e.g. `GET /api/pairing` → `{state: "qr"|"paired"|"idle", qr?: "2@…"}`.
- Make an unpaired bridge **hold the QR channel open** (or re-open it) instead
  of dead-ending, so pairing works at any time without a restart dance. This
  ties into issue 01's "unpaired behaviour" decision.
- `make pair-whatsapp-*` then polls the endpoint and renders — deterministic,
  no journal dependency, no `--since` window.

## Acceptance

- From a logged-out state, a single `make pair-whatsapp-pi` reliably renders a
  scannable QR with no manual `systemctl restart` first.
- After a successful scan, `curl :8092/api/health` returns 200 `connected:true`
  and the store has a device row.

## Files

- `deploy/scripts/whatsapp-pair.sh`
- `deploy/whatsapp/patches/` (if adding a pairing endpoint)
- `Makefile` (`pair-whatsapp-pi` / `pair-whatsapp-vm`)

## Comments

**2026-07-21 (scratch-loop iteration 4):** Mechanical minimum implemented —
`whatsapp-pair.sh` now: (1) `systemctl restart` (not `start`), so every
invocation reopens the QR channel; (2) polls the journal every 2s up to
`WHATSAPP_QR_POLL_SECS` (default 30) instead of sleep-5 + one-shot grep;
(3) anchors every poll's `--since` at the REMOTE wall-clock captured in the
restart invocation itself, so a QR from the old process life can never be
captured and rendered stale (critic-found blocker: the first-cut sliding
"30 sec ago" window left a ~28s stale-capture race); (4) prints a loud
SCAN WITHIN ~30 SECONDS warning (stale-PNG scans fail phone-side with zero
bridge-side evidence); (5) failure hint no longer says "restart and retry".
Makefile help text updated to "Restart ...". Implementer: qwen-implementer
(3 rounds, no stall this time); critic blockers fixed by the loop directly.

Tests: new `deploy/_lib/tests/test_whatsapp_pair.py` (7 tests, faked
ssh/qrencode/open PATH stack, runs in `make test-local`): restart-not-start,
poll-until-QR + warning, exit-3 budget exhaustion, restart-timestamp anchor
regression, configurable budget, usage exit-2, missing-qrencode exit-1.
`make test-local` green.

COUPLING (also commented in the script): once issue 01's ExecCondition gate
lands, this script's restart must pass the pairing override
(RADIOBOX_WA_PAIR_MODE=1 or whatever 01 implements) or pairing dead-ends —
01's implementation must update this script + tests in the same change.

**2026-07-21 (issue 01 implementation):** RESOLVED. Issue 01 landed the
ExecCondition gate using a tmpfs flag file
(`/run/radiobox-whatsapp.pairing`), not an env var — `whatsapp-pair.sh` now
creates it (`sudo install -m 0644 /dev/null ...`) over its existing ssh
channel *before* calling `systemctl restart` (required ordering: the gate
would otherwise decline the restart itself while unpaired), and removes it
in a `trap ... EXIT` so cleanup fires on both the success and the exit-3
(no-QR) paths. `test_whatsapp_pair.py` gained 2 tests asserting that
ordering. See issue 01's Comments for the full implementation writeup.

Still open before close: real-phone acceptance (from logged-out state, one
`make pair-whatsapp-pi` → scannable QR → paired `connected:true`); the
"better" path (bridge `GET /api/pairing` endpoint, hold-QR-open) as a
possible OpenSpec promotion.
