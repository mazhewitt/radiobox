## Why

The Pi-and-VM stack already runs a paired WhatsApp bridge per host (today used only for outbound shopping-list writes), and the household has a dedicated Jarvis phone with PAYG SIM. Inverting the bridge — letting the family drive Radiobox by typing into a dedicated Jarvis WhatsApp group — adds a remote-control surface (and a much faster dev loop for UTM) for free: the pairing, per-host JID split, and outbound send path are already proven. Phase 3 is the right moment because both hosts already run the bridge as a Quadlet service and the orchestrator already wraps it.

## What Changes

- **Inbound channel from WhatsApp.** Extend the pinned `verygoodplugins/whatsapp-mcp` Go bridge fork with `WHATSAPP_INBOUND_WEBHOOK_URL`; the bridge POSTs each incoming message (with `chat_jid`, `sender_jid`, `message_id`, `text`, `timestamp`) to the orchestrator, retrying with backoff on 5xx. No SQLite polling.
- **Reaction endpoint on the bridge.** Add `POST /api/react { message_id, emoji }` to the same bridge fork so the orchestrator can stamp ▶️ / ❌ on the originating message.
- **New orchestrator endpoint `POST /whatsapp/inbound`.** Accepts the bridge payload, filters by group-JID allowlist (`RADIOBOX_CONTROL_GROUP_JID`, mirroring the existing `RADIOBOX_SHOPPING_LIST_GROUP_JID` pattern), dedupes by `message_id` via a small in-memory LRU (~256 entries), and dispatches the text through the same skill-picker → tool path that ASR text uses today.
- **Two dedicated Jarvis groups, one per host.** Prod group → Pi; dev group → UTM. Same Jarvis account, multi-device pairing. Any message from a non-allowlisted JID is dropped with 200 OK.
- **Authorisation is group membership.** No sender-phone allowlist, no `@jarvis` prefix gating, no per-user prefs.
- **Audio side-effects mirror voice.** Canned acks + Piper TTS still play on the kitchen speaker for WA-originated commands — so anyone in earshot hears that the device is responding. No "suppress audio" flag.
- **Dual-presenter for prose-output tools.** Tools whose primary result is prose (weather, now-playing, etc.) speak the answer through TTS *and* send the same prose back as a WhatsApp reply via the existing `/api/send`, so a remote user can read it. Same tool result, two presenters.
- **Emoji-only acks on the WA side.** ▶️ on dispatch success, ❌ on picker failure or tool error. No per-tool emojis.
- **New error kinds.** `whatsapp_inbound_dropped` (allowlist miss or dedup hit, logged not surfaced), `whatsapp_react_failed` (analogous to existing `whatsapp_send_failed`, non-fatal: kitchen TTS still played).
- **Operator flow piggybacks on existing pairing.** `make pair-whatsapp-{pi,utm}` is unchanged; operator creates the two Jarvis groups, runs `make list-whatsapp-groups-{pi,utm}` to discover JIDs, sets `RADIOBOX_CONTROL_GROUP_JID` per host.

## Capabilities

### New Capabilities

- `whatsapp-control`: inbound text-command surface from a dedicated Jarvis WhatsApp group — webhook ingestion, JID allowlist, message-id dedup, dispatch through the existing skill-picker path, emoji reactions on the WA side, dual-presenter (TTS + WA prose reply) for prose-output tools, bridge fork patches (inbound webhook + react endpoint), and per-host configuration.

### Modified Capabilities

(None — the existing skill picker, tool surface, TTS, and shopping-list-write specs continue to hold their current contracts. The WA channel is an additional caller into the same tool dispatch; spec-level requirements of those capabilities do not change.)

## Impact

- **Targets:** Pi (prod) and UTM (dev). Same change shape on both, distinguished only by `RADIOBOX_CONTROL_GROUP_JID` value. Single-household assumption (per `project_deployment_single_household`).
- **Content tiers:** None affected. WA is geo-neutral; bridge already runs outside gluetun.
- **Phase:** Phase 3 (on-VM containers / Quadlet) — both hosts already run `radiobox-whatsapp.service`.
- **Code:**
  - Bridge fork (Go) — new env var `WHATSAPP_INBOUND_WEBHOOK_URL`, new endpoint `POST /api/react`, retry policy for the outbound webhook. Pinned commit in the deployment moves forward.
  - `crates/radiobox-orchestrator/src/whatsapp.rs` — extend `BridgeClient` with `react(message_id, emoji)`.
  - New module `crates/radiobox-orchestrator/src/whatsapp_inbound.rs` — webhook handler, JID allowlist, dedup LRU, dispatch wiring.
  - HTTP routing — add `POST /whatsapp/inbound` to the axum router.
  - TTS/result-presentation layer — thread an optional `wa_reply_to: Option<{ chat_jid, message_id }>` through the picker → dispatch call so prose results can fan out to a WA reply.
  - `/health` — extend the existing `whatsapp` block to surface `inbound_listener: bool`.
- **Config:** New env `RADIOBOX_CONTROL_GROUP_JID` (per host) and `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE` (default 256). Bridge gains `WHATSAPP_INBOUND_WEBHOOK_URL=http://127.0.0.1:<orch_port>/whatsapp/inbound`.
- **Quadlet:** No new units. `radiobox-whatsapp.container` env additions; `radiobox-orchestrator.container` env additions. Both hosts already use host networking, so loopback works.
- **Deploy/docs:** `make pair-whatsapp-{pi,utm}` unchanged; `make list-whatsapp-groups-{pi,utm}` unchanged. DESIGN.md updates around D6 (bridge topology) and the error-kinds list.
- **Memory touched:** `reference_whatsapp_mcp`, `project_jarvis_phone`, `project_deployment_single_household`, `feedback_picker_corpus_actual_family_phrasings` (do *not* augment picker corpus with synthetic WA examples in v1).
