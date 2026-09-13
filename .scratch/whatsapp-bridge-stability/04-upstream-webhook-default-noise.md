# Bridge spams "Error sending webhook … localhost:8769 connection refused" — upstream default webhook, not the Radiobox inbound patch

Status: done — Loki regression check passed 2026-09-13: last `Error sending webhook … localhost:8769` line was **2026-08-08 15:34**, zero since across 30+ days, while the bridge is alive and receiving (`/health` → `inbound_listener:true`, `inbound_last_seen_at` today). Both halves hold.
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

## Triage step 1 executed (scratch-loop, 2026-08-04)

Read the pinned upstream source directly — `verygoodplugins/whatsapp-mcp` at
`ba186471` (the sha in `deploy/whatsapp/upstream.yml`), cloned and read offline.
The hypothesis is **confirmed**, and two things came out of it that change what
this issue can do next.

**1. The hypothesis is right, and the noise is unavoidable in the current
build.** `whatsapp-bridge/webhook.go:41-45`:

```go
func sendWebhookPayload(payload WebhookPayload) {
	webhookURL := os.Getenv("WEBHOOK_URL")
	if webhookURL == "" {
		webhookURL = "http://localhost:8769/whatsapp/webhook"
	}
	…
	fmt.Printf("Error sending webhook: %v\n", err)   // ← the exact Loki line
```

We never set `WEBHOOK_URL` (only `WHATSAPP_INBOUND_WEBHOOK_URL`, in
`radiobox-whatsapp.container.j2:40`), so every forwarded message POSTs to a port
nothing listens on.

**The recorded decision's mechanism does not exist.** "Disable the upstream
webhook in the image build / entrypoint env" cannot be done with env alone:
`WEBHOOK_URL=""` is indistinguishable from unset and falls through to the same
hardcoded default. There is no `WEBHOOK_ENABLED`, no nil guard, no other switch
in the file. Disabling it requires **editing upstream code** — i.e. extending
`patches/0001-radiobox-hooks.patch` to return early from `sendWebhookPayload`
when `WEBHOOK_URL` is unset. That is a normal-sized change for us (we already
patch `main.go` and ship four Go files with build-gated tests), but it is a
different decision from the one recorded, so it needs saying out loud.

**2. The gating precondition evaluates FALSE.** The decision above says: *"triage
step 1 must first confirm the upstream webhook fires for the same event set the
Radiobox patch already delivers. If it carries classes the patch misses,
disabling it hides a real gap, and this issue reopens as a coverage question."*
It does carry classes the patch misses. The two conditions, side by side:

| | fires when |
|---|---|
| upstream (`main.go:1142-1156`) | `(FORWARD_SELF ∨ ¬IsFromMe) ∧ (text ≠ "" ∨ mediaType == "image")` |
| Radiobox patch (`0001-radiobox-hooks.patch`) | `¬IsFromMe ∧ text ≠ ""` |

`FORWARD_SELF` is unset in our deploy and **defaults to `true`**
(`main.go:40`, `getEnvBool("FORWARD_SELF", true)`). So upstream's set is a
strict superset, by two classes:

- **self-sent text** — messages from the *paired phone's own account*. Worth a
  human's eye specifically: it is the class a "message Radiobox from my own
  phone" flow would land in, and the patch drops it on the floor today.
- **image-only messages** (no caption) — no plausible Radiobox use, listed for
  completeness.

Nothing is *lost* by disabling, because both classes already go nowhere — the
port is refused and always has been. But that is the coverage question the gate
was written to force, so per its own terms this stops here rather than shipping
past it.

**What a human needs to decide (two lines):**

1. Is the self-sent class in or out? If "out, Radiobox is inbound-only", the
   noise fix is unblocked as written below. If "in", that is a new capability on
   `whatsapp-control` and a change of its own, and this issue waits behind it.
2. Given (1) is "out": approve patching upstream rather than setting env — skip
   `sendWebhookPayload` when `WEBHOOK_URL` is unset, leaving upstream behaviour
   byte-identical for anyone who *does* set it.

With those two answers this is a small, well-bounded loop item: one hunk added
to `0001-radiobox-hooks.patch`, one `radiobox_webhook_gate_test.go` alongside
the existing patch tests (stdlib `httptest` only, gated by the Containerfile's
`go test ./...`), no runtime config change, no Quadlet change.

## Files / pointers

- `deploy/whatsapp/Containerfile` (fetches upstream at build)
- `deploy/whatsapp/patches/radiobox_*.go` (the Radiobox webhook patch)
- Loki: `{unit="radiobox-whatsapp.service"} |= "Error sending webhook"`
- Sibling issues: 01 (restart policy — ExecCondition gate implemented
  2026-07-21), 02 (pair workflow — mechanical fix implemented 2026-07-21),
  03 (unpaired-vs-down observability)

## Decisions (mazda, 2026-08-05) — the gate is cleared

**1. Self-sent messages are out of scope.** In mazda's words: *"actions from
jarvis are always from other people chatting on the Jarvis Control group chat.
Jarvis responds on that chat."* Commands arrive from *other* participants, so
they are never `IsFromMe`; the only self-sent traffic is Jarvis's own outgoing
replies, which there is no reason to feed back in. The coverage question the
gating precondition raised is therefore answered "no gap" — the upstream
webhook's extra classes carry nothing Radiobox wants, and disabling it loses
nothing.

**2. Patching upstream is approved.** Extend
`patches/0001-radiobox-hooks.patch` so `sendWebhookPayload` returns early when
`WEBHOOK_URL` is unset, instead of falling through to the hardcoded
`localhost:8769`. Upstream behaviour stays byte-identical for anyone who does
set the variable. Add a Go test alongside the existing patch tests
(stdlib `httptest` only, gated by the Containerfile's `go test ./...`).

This unblocks implementation: `Status` back to `ready-for-agent`.

## Comments

### 2026-08-05 — implemented (scratch-loop, opus-implementer)

`sendWebhookPayload` now returns early when `WEBHOOK_URL` is unset or empty,
instead of falling through to upstream's hardcoded
`http://localhost:8769/whatsapp/webhook`. When the variable **is** set the
function is byte-identical to upstream — same request, headers, logging and
error handling.

- `patches/0001-radiobox-hooks.patch` — new hunk against
  `whatsapp-bridge/webhook.go`.
- `patches/radiobox_webhook_gate_test.go` — new, `package main`, stdlib only.
- `Containerfile` — matching `COPY` line, so the file reaches the build.
- `patches/radiobox_inbound.go` — header comment corrected. It claimed "we keep
  both so upstream behaviour is unchanged", which this change makes false in
  the unset case; it now states the one deliberate divergence.

Verified by reproducing the Containerfile's own build gate against a fresh
clone at the pinned SHA `ba186471a057da8fa9c908e2e3edfcf9f483acc1`, inside
`golang:1.25-bookworm`: `git apply` clean, `go vet ./...` OK, `go test ./...`
OK, `go build` OK. `make test-local` EXIT=0.

Mutation-verified independently, not just self-reported: restoring upstream's
`webhookURL = "http://localhost:8769/whatsapp/webhook"` assignment turns **3 of
the 4 new tests RED**; restored, green again. The failure text is the reported
production symptom verbatim.

Two notes worth keeping:

- The upstream suite was *already* emitting ~8 `connection refused` lines per
  test run for the same reason. The noise was never only a prod phenomenon.
- `TestSendWebhookPayloadDoesNotHitHardcodedDefault` binds the hardcoded port
  and `t.Skip`s if it cannot. A skip does not fail `go test`, so it can
  contribute nothing in a constrained build environment — deliberately kept as
  a supplement rather than promoted to a hard failure, because the two stdout
  assertions already catch the regression on their own and a fixed-port bind
  should not be able to break an image build. Its doc comment now says so.

**Still outstanding — triage step 3, the actual regression check.** Nothing has
been deployed. Once the image ships, confirm
`{unit="radiobox-whatsapp.service"} |= "Error sending webhook"` goes quiet in
Loki *while* an inbound WhatsApp command still works end-to-end. Both halves
matter: silence alone would also be what a broken bridge looks like.
