## Why

When WhatsApp rejects the bridge's advertised web version (405, `events.ClientOutdated`) the store is still paired, no unpaired sentinel exists, and the bridge sits at health 503. A shopping-list add then says "I couldn't reach WhatsApp, please try again", which never helps. Source: `.scratch/whatsapp-bridge-stability/06-client-outdated-405-silent-death.md`, unit 2 (layer B, decided 2026-11-11, Maz).

## What Changes

- Bridge patch: `GET /api/health` gains `reason` (`client_outdated` | `logged_out` | `disconnected`) on a 503, set from the whatsmeow event handler (`deploy/whatsapp/patches/radiobox_health.go`). `connected` and `status` are unchanged; a connected bridge carries no `reason`.
- Orchestrator: on a bridge-Unreachable shopping-list failure with no unpaired sentinel, read the bridge's `/api/health` (3 s timeout, fail open to `down`). `reason=client_outdated` speaks "WhatsApp needs a software update before I can send messages." and logs `whatsapp.failure=outdated`. Precedence: sentinel `unpaired` > bridge `client_outdated` > `down`. Envelope kind (`whatsapp_unreachable`) and HTTP 503 are unchanged.
- Orchestrator `/health` `whatsapp.reason` reports the bridge's reason when it sends one (falls back to the previous text otherwise).

## Impact

- Affected specs: `shopping-list-write` (MODIFIED requirement, one scenario added).
- No new error kind, so `mcp-tool-surface` is unchanged. No resolver contract change.
