# Bridge spams "Error sending webhook … localhost:8769 connection refused" — upstream default webhook, not the Radiobox inbound patch

Status: ready-for-agent (triaged 2026-08-01 — decision recorded below)
Priority: low
Reported: 2026-07-21
Reporter: mazda (spotted during the ASR-deadline diagnosis — recurring in Loki)

## Symptom

`radiobox-whatsapp` logs a steady stream of:

```
Error sending webhook: Post "http://localhost:8769/whatsapp/webhook": dial tcp [::1]:8769: connect: connection refused
```

Seen repeatedly across the 2h window checked on 2026-07-21; present within
the prior 24h too. Bridge has been up since 2026-07-12.

## What it is NOT

The Radiobox inbound patch is correctly configured: the running container's
env has `WHATSAPP_INBOUND_WEBHOOK_URL=http://127.0.0.1:8080/whatsapp/inbound`
(verified via `podman exec … env` on the Pi), which is the orchestrator's
inbound handler per `radiobox-whatsapp.container.j2`.

## Hypothesis

The vendored upstream bridge (verygoodplugins/whatsapp-mcp Go bridge) has
its OWN webhook feature with a hardcoded/default target of
`localhost:8769/whatsapp/webhook`, separate from the Radiobox patch's env
var. Nothing listens on 8769, so every triggering event logs a failed POST.
Needs confirmation in the vendored source (fetched at image build; patches
under `deploy/whatsapp/patches/`).

## Why it matters (mildly)

- Log noise shipped to Loki on every event — pollutes error queries (it
  shows up in every `|~ "(?i)error"` sweep).
- If the upstream webhook path fires for events the Radiobox patch does
  NOT deliver, we may be silently missing message classes; if it fires for
  the same messages, it's pure waste. Worth knowing which.

## Triage steps

1. Find the upstream webhook code path in the bridge source (image build
   fetches it; check what env/config disables it or points it elsewhere).
2. Decide: disable the upstream webhook feature in the image build /
   entrypoint env, or point it at the orchestrator too if it carries
   events the patch webhook misses.
3. Regression: after the fix, the "Error sending webhook" line should
   disappear from Loki while inbound WhatsApp commands keep working.

## Decision (mazda, 2026-08-01)

**Disable the upstream webhook in the image build / entrypoint.** The log noise
is the actual harm — it lands in every `|~ "(?i)error"` sweep and buries real
bridge failures.

**Gating precondition, not a follow-up:** triage step 1 must first confirm the
upstream webhook fires for the same event set the Radiobox patch already
delivers. If it carries classes the patch misses, disabling it hides a real
gap, and this issue reopens as a coverage question.

Re-pointing it at the orchestrator was rejected: it would deliver a
differently-shaped upstream payload to a handler written for the patch's
format, and if both fire for one message the orchestrator sees each inbound
command twice. Double execution on a command surface is a worse failure than
log noise, so that path would need handler-side dedupe first — far more than a
noise fix.

## Files / pointers

- `deploy/whatsapp/Containerfile` (fetches upstream at build)
- `deploy/whatsapp/patches/radiobox_*.go` (the Radiobox webhook patch)
- Loki: `{unit="radiobox-whatsapp.service"} |= "Error sending webhook"`
- Sibling issues: 01 (restart policy — ExecCondition gate implemented
  2026-07-21), 02 (pair workflow — mechanical fix implemented 2026-07-21),
  03 (unpaired-vs-down observability)
