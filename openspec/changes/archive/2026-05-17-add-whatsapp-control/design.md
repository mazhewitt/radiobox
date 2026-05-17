## Context

The `verygoodplugins/whatsapp-mcp` Go bridge has been running as a Quadlet service on both Pi and UTM since the shopping-list-write change. Today it exposes only `GET /api/health` and `POST /api/send` over HTTP; the bridge's underlying `whatsmeow` library is fully bidirectional and already persists inbound messages to its SQLite store (`/app/store/messages.db`), but no inbound surface is exposed to the orchestrator. The bridge is pinned by commit in the build (out-of-tree fork pattern) and runs **outside** gluetun on host networking — the same network namespace as the orchestrator. Pairing is operator-initiated and survives container restarts via a named podman volume.

The orchestrator already has `/say` — a text-in, dispatch-out HTTP endpoint that constructs a `radiobox_voice::Utterance { text, audio: None }`, hands it to `state.skill_router.route(...)`, fires TTS via `maybe_speak_tts_fallback`, and returns the result envelope (see `crates/radiobox-orchestrator/src/http.rs` around line 413). This is the same `SkillRouter` the voice (`/listen`) path uses; the only difference is that `/say` skips ASR.

WhatsApp inbound is therefore a **thin adapter on top of an existing dispatch path**. The architectural work is at three layers:

1. **Bridge fork (Go)** — add a webhook OUT for inbound messages and a `POST /api/react` for outbound emoji.
2. **Orchestrator (Rust)** — new `POST /whatsapp/inbound` handler that auths by JID, dedupes by `message_id`, calls into the existing skill-router code path, and renders the result as ▶️/❌ reactions plus an optional WA prose reply.
3. **Operator surface** — one new env var per host (`RADIOBOX_CONTROL_GROUP_JID`) and a corresponding env var on the bridge (`WHATSAPP_INBOUND_WEBHOOK_URL`); no new Quadlet units, no new pairing flow.

## Goals / Non-Goals

**Goals:**

- Make the existing tool surface (everything `/say` already reaches) drivable from a dedicated Jarvis WhatsApp group.
- Mirror the voice path's audio side-effects fully — kitchen speaker still emits canned acks and Piper TTS — so the device remains audibly responsive when commanded remotely.
- Give the remote (WA) user terse, unambiguous feedback: ▶️ for dispatch success, ❌ for picker/tool failure; prose-output tools also reply with the spoken text.
- Keep prod (Pi) and dev (UTM) cleanly separated using the same per-host JID pattern already proven by `RADIOBOX_SHOPPING_LIST_GROUP_JID`.
- Add no new external dependencies and no new processes — extend the existing bridge fork and the existing orchestrator HTTP service.

**Non-Goals:**

- No new tools. The change adds an input channel, not capabilities.
- No prefix gating (`@jarvis ...`) — dedicated chat means every message is a command.
- No sender-phone allowlist or per-user prefs. Group membership is the auth model.
- No reactions other than ▶️/❌. No per-tool emojis.
- No tuning of the skill-picker corpus for WA phrasings in v1 (per `feedback_picker_corpus_actual_family_phrasings`).
- No multi-household / second-site routing (per `project_deployment_single_household`).
- No retry from the orchestrator side for failed reactions or prose replies — kitchen TTS already played, so the command isn't silent. Log and move on.
- No persistence of the dedup table across orchestrator restarts. An in-memory LRU is enough; at-least-once after a restart in the rare overlap window is acceptable (dispatch is idempotent for `stop`, last-write-wins for `play`).

## Decisions

### D1. Inbound via webhook from the bridge, not SQLite tailing

The bridge pushes each inbound `whatsmeow` message to `POST $WHATSAPP_INBOUND_WEBHOOK_URL`. The orchestrator does not read the bridge's SQLite.

**Alternative considered:** A sidecar that polls/tails `/app/store/messages.db` from outside the bridge container. Rejected because (a) it adds a new process and a cross-container file dependency, (b) polling has user-visible latency (~1–2s), and (c) cursor bookkeeping (last-seen message_id per chat) is state that has to be persisted somewhere new. The bridge already has the message in memory at the moment it arrives — push is cheaper than pull.

**Payload schema** (bridge → orchestrator, JSON):

```json
{
  "chat_jid": "<group-jid>@g.us",
  "sender_jid": "<phone>@s.whatsapp.net",
  "message_id": "3EB0...",
  "text": "play placebo on spotify",
  "timestamp": "2026-05-17T14:23:11Z"
}
```

Only text messages are forwarded in v1. Images, audio, reactions, and edits are silently dropped by the bridge before the webhook fires.

### D2. Reactions over a new `POST /api/react` on the bridge

The bridge gains:

```
POST /api/react
Content-Type: application/json
{ "message_id": "3EB0...", "chat_jid": "<group-jid>@g.us", "emoji": "▶️" }
→ 200 { "success": true,  "message": "..." }
→ 4xx { "success": false, "message": "<reason>" }
```

The `chat_jid` is required because the underlying `whatsmeow` API addresses reactions by `(chat, message_id)`. Errors map to `BridgeError::SendFailed` / `Unreachable` exactly as `/api/send` does today, and the new orchestrator-side error kind is `whatsapp_react_failed`.

**Alternative considered:** Reply with a text message ("▶️ playing placebo") instead of reacting. Rejected because reactions are visually unobtrusive in a chat that may see many commands per evening; a chat full of "▶️" reply messages becomes a wall of bot chatter. Reactions cluster on the original message, which is what humans use too.

### D3. Allowlist by `chat_jid` only; sender_jid is logged for traceability

The orchestrator config grows `RADIOBOX_CONTROL_GROUP_JID` (single value per host, mirroring `RADIOBOX_SHOPPING_LIST_GROUP_JID`). On webhook receipt, the orchestrator compares `chat_jid` against the allowlisted value; mismatch → 200 OK, log at `debug` (kind `whatsapp_inbound_dropped`), no reaction, no dispatch.

**Alternative considered:** Sender-phone allowlist. Rejected because group membership is already the social gate the household uses for the shopping-list group, and adding a second allowlist is config drift. If a stranger were ever added to a Jarvis group, the family can remove them in WhatsApp — security-by-group-membership matches user mental model.

**Alternative considered:** Multiple control JIDs per host (e.g., kids' group + parents' group). Rejected for v1 — single-household, single dedicated chat per env. Easy to widen later by making the env a comma-separated list.

### D4. Dedup via in-memory LRU keyed on `message_id`

The bridge retries the webhook on orchestrator 5xx, so duplicates are expected. The orchestrator keeps a fixed-size LRU (default 256, override `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE`). On hit: 200 OK, no react, no dispatch, debug log. On miss: insert, then dispatch.

256 entries comfortably covers the active retry window plus any reasonable bridge backlog after an orchestrator restart. The LRU is in-process and unsynchronised — webhook handler is single-task per-request and the LRU is wrapped in a `Mutex` or `tokio::sync::Mutex` since axum can serve handlers on different worker tasks.

**Trade-off:** an orchestrator restart wipes the LRU. A message that arrives, dispatches, then triggers a bridge retry across the restart will dispatch twice. Mitigation: `stop`/`pause`/`resume`/`volume_*` are idempotent; `play_*` is last-write-wins (already true for concurrent voice commands). Worst case: the same song starts twice. Acceptable.

**Alternative considered:** Persist `seen_message_ids` to disk or sqlite. Rejected — adds I/O on every inbound message for a vanishingly rare window of duplication.

### D5. Dispatch through the existing skill-router, not a new code path

The webhook handler builds a `radiobox_voice::Utterance { text, audio: None }` exactly like `post_say` does, and calls `state.skill_router.route(&ctx, utterance)`. This means:

- Every skill claim/picker/aggregator behavior the voice path has is inherited automatically.
- The Spotify regex claim, the BBC keyword precedence, the picker overlay — all reused.
- New tools added in future automatically work over WA with zero change.

The handler must thread a small piece of new context: **where the result should be echoed**. We add an optional `wa_reply_to: Option<WaReplyTarget>` on the `OrchestratorContext` (struct field, default `None`), where:

```rust
struct WaReplyTarget {
    chat_jid: String,
    message_id: String,
}
```

When set, the result-presentation layer (today in `maybe_speak_tts_fallback` and the error path) checks this field and, in addition to the existing TTS behavior, calls `BridgeClient::react(...)` and — if the result has a prose payload — `BridgeClient::send(chat_jid, prose)`.

**Alternative considered:** A second router instance scoped to WA. Rejected — diverging code paths is exactly how voice and WA would drift in behavior. The "WA mirrors voice" decision (from explore) requires a single dispatch path.

### D6. Dual-presenter for prose-output tools

The new `WaReplyTarget` plumbing is the substrate. The presentation logic is:

- **On dispatch success (any tool):** call `BridgeClient::react(message_id, "▶️")`. If success, done. If failure, log `whatsapp_react_failed` and move on; the kitchen TTS already played.
- **On prose-output tools** (`now_playing`, weather, etc. — identified by the shape of the result envelope's `result` payload having a "spoken_text" / "prose" field): additionally call `BridgeClient::send(chat_jid, prose)` with the same text the TTS spoke. The voice channel said it; the WA channel reads it.
- **On picker failure or tool error:** `BridgeClient::react(message_id, "❌")`. The existing spoken refusal/error fires in the kitchen unchanged.

The way `maybe_speak_tts_fallback` already inspects the result is the natural extension point; we read the same "spoken_text"-shaped field and fan out to WA.

**Alternative considered:** Send every tool's result as WA prose, not just prose-output tools. Rejected — for a "play placebo" command the kitchen is already playing music; replying "Playing placebo" in WA is redundant when the ▶️ reaction already conveys success. Prose-reply is for cases where the *value of the tool is the answer*.

### D7. Bridge fork retry policy for the inbound webhook

The bridge fork patch implements:

- HTTP POST to `WHATSAPP_INBOUND_WEBHOOK_URL` with 5s timeout.
- On 2xx: success, log and move on.
- On 5xx or network error: retry with exponential backoff: 1s, 2s, 5s, 10s (max 4 attempts, ~18s total wall clock).
- On 4xx: do **not** retry. Log at warn — 4xx means the orchestrator deliberately rejected (e.g., malformed payload) and retry won't help.
- After max retries: drop the message, log at error. (We're not building a persistent queue; an orchestrator that's down for >18s gets dropped messages. Acceptable for a single-household dev/prod stack.)

If `WHATSAPP_INBOUND_WEBHOOK_URL` is unset, the bridge does NOT attempt any webhook delivery — preserves the current "outbound-only" behavior for any host that hasn't opted in.

### D8. Topology and config

```
                ┌──────────────────────────────┐
                │   Jarvis WhatsApp account    │
                │   (multi-device pairing)     │
                └──────┬────────────────┬──────┘
                       │                │
              Jarvis-prod group   Jarvis-dev group
                       │                │
                       ▼                ▼
              ┌────────────────┐  ┌──────────────────┐
              │ Pi             │  │ UTM (laptop)     │
              │                │  │                  │
              │ wa-bridge ────►│  │ wa-bridge ──────►│  POST /whatsapp/inbound
              │ :8092          │  │ :8092            │  (host-localhost)
              │                │  │                  │
              │ orchestrator   │  │ orchestrator     │
              │ (host net)     │  │ (host net)       │
              └────────────────┘  └──────────────────┘
```

Per-host env:

| Var | Where | Pi value | UTM value |
|---|---|---|---|
| `RADIOBOX_CONTROL_GROUP_JID` | orchestrator | `<prod-jid>@g.us` | `<dev-jid>@g.us` |
| `WHATSAPP_INBOUND_WEBHOOK_URL` | bridge | `http://127.0.0.1:8088/whatsapp/inbound` | same |
| `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE` | orchestrator (optional) | unset (default 256) | unset |

Loopback works on both because the bridge and orchestrator share the host network namespace.

### D9. Operator pairing flow is unchanged

The operator:

1. Creates two new WhatsApp groups (one for prod, one for dev), adds the Jarvis phone + family members.
2. Runs `make list-whatsapp-groups-{pi,utm}` to discover JIDs (existing tooling).
3. Sets `RADIOBOX_CONTROL_GROUP_JID` per host in the env file the Quadlet unit reads.
4. Redeploys; webhook URL and react endpoint are baked into the bridge image.

No new Make target. No QR-pair re-run.

### D10. Health surface extension

`GET /health` currently reports a `whatsapp` block: `{ reachable, base_url, last_check, group_jid, reason? }`. We extend with:

- `control_group_jid: string` (the configured WA control JID; empty string if unset)
- `inbound_listener: true` (always true for this orchestrator build — `POST /whatsapp/inbound` is wired)
- `inbound_last_seen_at: ISO8601 | null` (set on every successful webhook receipt, useful for debugging "is the bridge actually pushing?")

This stays consistent with the existing "we cannot resolve JIDs at startup" behavior — a misconfigured `RADIOBOX_CONTROL_GROUP_JID` surfaces on first WA inbound (dropped + logged), not at startup.

## Risks / Trade-offs

- **Bridge fork divergence.** [Carrying two patches in our fork (`WHATSAPP_INBOUND_WEBHOOK_URL` + `/api/react`) increases the chance of upstream merge pain.] → Mitigation: confine both patches to clearly-marked Go files (e.g., `radiobox_inbound.go`, `radiobox_react.go`) and avoid touching existing handlers. Pin commit + record patches in `deploy/whatsapp-bridge/patches/`.
- **Webhook delivered while orchestrator restarting.** [Bridge retries last ~18s, then drops.] → Mitigation: orchestrator restarts are routine (deploys) but typically <10s. Drops are visible in bridge logs (error-level). If this becomes a real problem, the bridge can grow a small on-disk queue — out of scope for v1.
- **Dedup LRU lost on restart.** [In-flight bridge retry across an orchestrator restart can double-dispatch.] → Mitigation: tools are idempotent (`stop`) or last-write-wins (`play`). Documented behavior. No persistent queue.
- **Reaction failure leaves WA user without feedback.** [If `POST /api/react` fails, the remote user sees no ▶️/❌ and may re-send.] → Mitigation: kitchen TTS still plays, so anyone in earshot hears what happened; remote user can `/health`-equivalent (later) or just try again — the dedup LRU will swallow exact duplicates.
- **Picker accuracy on WA text.** [Picker corpus is ASR-tuned; WA users may phrase differently.] → Mitigation: do not augment the corpus in v1 (per `feedback_picker_corpus_actual_family_phrasings`). Monitor activations buffer for WA-origin turns once shipped; tune later if needed.
- **Group membership creep.** [Anyone added to the Jarvis group can drive the device.] → Mitigation: the household controls group membership and the Jarvis account. Documented as the auth model. No code-level change makes this safer without contradicting D3.
- **Prose dual-reply doubles WhatsApp message volume.** [Every prose tool now produces a WA reply on top of TTS.] → Mitigation: only prose-output tools fan out; control verbs (play/stop/skip/volume) just react. Volume is low in practice.

## Migration Plan

1. **Bridge fork:** land the two Go patches (inbound webhook + react endpoint), bump the pinned commit, rebuild the bridge image. The unpatched bridge keeps working — both new env/endpoint are no-ops if unused.
2. **Orchestrator:** ship `BridgeClient::react`, the inbound HTTP route, the LRU, the `WaReplyTarget` plumbing. Behavior change is fully gated on `RADIOBOX_CONTROL_GROUP_JID` being set — empty = old behavior, no inbound dispatch.
3. **UTM first:** set `WHATSAPP_INBOUND_WEBHOOK_URL` on the UTM bridge and `RADIOBOX_CONTROL_GROUP_JID` on the UTM orchestrator. Create the dev WhatsApp group. Smoke-test "play radio 4", "stop", "skip", "volume up" and prose-output (`now_playing`).
4. **Pi second** once UTM is clean: create the prod WhatsApp group, repeat the env config on Pi.
5. **Rollback:** unset `RADIOBOX_CONTROL_GROUP_JID` (orchestrator silently drops all inbound), and/or unset `WHATSAPP_INBOUND_WEBHOOK_URL` on the bridge (bridge stops pushing). The old image works either way — patches are additive.

## Open Questions

- Should the orchestrator distinguish between `sender_jid` ∈ family vs an unknown sender added by mistake, and log them at different levels? (Not in v1; revisit if it ever happens.)
- Long-term, do we want a `/health` view of the *bridge's* inbound retry queue depth? Needs a bridge HTTP endpoint to expose it. (Not in v1.)
- If multi-message commands ever become a thing ("play X. and turn the volume up."), is that handled at the picker level or by splitting at the WA boundary? (Not in v1 — single message, single command, same as voice.)
