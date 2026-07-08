# Re-pair workflow is non-deterministic: start-not-restart + journal-scrape + QR-channel-closed dead-end

Status: ready-for-agent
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
