# whatsapp-control Specification

## Purpose
TBD - created by archiving change add-whatsapp-control. Update Purpose after archive.
## Requirements
### Requirement: The system accepts text commands from a dedicated WhatsApp group

The system SHALL accept commands typed into a dedicated Jarvis WhatsApp group (one per host: prod on Pi, dev on UTM) and dispatch them through the same skill-router / tool path that ASR-derived text uses, with no WhatsApp-specific tool surface. The group whose JID matches `RADIOBOX_CONTROL_GROUP_JID` on the receiving host SHALL be the only group authorised to drive that host; messages from any other chat SHALL be dropped without dispatching.

#### Scenario: Allowlisted group message dispatches via the existing skill router

- **WHEN** the WhatsApp bridge POSTs `{ "chat_jid": "<configured-jid>", "sender_jid": "<any>", "message_id": "M1", "text": "play radio 4", "timestamp": "<iso>" }` to `POST /whatsapp/inbound`
- **AND** `RADIOBOX_CONTROL_GROUP_JID` equals `<configured-jid>`
- **AND** `M1` is not present in the dedup LRU
- **THEN** the orchestrator constructs a text-only `Utterance` and calls the same `SkillRouter::route` entry point used by `/say`
- **AND** the resolved tool runs (e.g. `play_live_radio` for `bbc_radio_fourfm`)
- **AND** the kitchen-side audio side-effects (canned ack + Piper TTS) fire exactly as they would for a voice-originated command

#### Scenario: Non-allowlisted chat is dropped

- **WHEN** the bridge POSTs an inbound message whose `chat_jid` does not equal `RADIOBOX_CONTROL_GROUP_JID`
- **THEN** the orchestrator responds `200 OK`
- **AND** does not invoke the skill router
- **AND** does not attempt any WhatsApp reaction
- **AND** logs the event at debug level with kind `whatsapp_inbound_dropped` and reason `chat_jid_mismatch`

#### Scenario: Empty `RADIOBOX_CONTROL_GROUP_JID` disables inbound dispatch

- **WHEN** `RADIOBOX_CONTROL_GROUP_JID` is unset or empty on the host
- **AND** the bridge POSTs any inbound message
- **THEN** the orchestrator responds `200 OK`
- **AND** does not invoke the skill router
- **AND** logs the event at debug level with kind `whatsapp_inbound_dropped` and reason `control_jid_unset`

### Requirement: The WhatsApp bridge pushes inbound messages to the orchestrator over a webhook

The pinned `verygoodplugins/whatsapp-mcp` Go bridge fork SHALL, when `WHATSAPP_INBOUND_WEBHOOK_URL` is set, POST a JSON payload to that URL for every text message the bridge receives in a chat where Jarvis is a member, retry on 5xx with exponential backoff (1s, 2s, 5s, 10s; max 4 attempts), and NOT retry on 4xx. When `WHATSAPP_INBOUND_WEBHOOK_URL` is unset, the bridge SHALL NOT attempt webhook delivery and SHALL preserve its current outbound-only behavior. Non-text events (images, audio, reactions, edits) SHALL be silently dropped without webhook delivery in v1.

#### Scenario: Bridge POSTs inbound text to the configured webhook

- **WHEN** the bridge's `whatsmeow` session receives a text message in a chat
- **AND** `WHATSAPP_INBOUND_WEBHOOK_URL` is set to `http://127.0.0.1:8088/whatsapp/inbound`
- **THEN** the bridge POSTs `{ chat_jid, sender_jid, message_id, text, timestamp }` to that URL with a 5 second timeout
- **AND** logs the delivery outcome at info level

#### Scenario: Bridge retries on 5xx with exponential backoff

- **WHEN** the bridge POSTs an inbound message
- **AND** the orchestrator returns HTTP 503 on the first attempt
- **THEN** the bridge retries after 1s
- **AND** if still failing, after 2s, 5s, 10s (max 4 attempts total)
- **AND** if all attempts fail, drops the message and logs at error level

#### Scenario: Bridge does not retry on 4xx

- **WHEN** the bridge POSTs an inbound message
- **AND** the orchestrator returns HTTP 400
- **THEN** the bridge logs at warn level and does not retry

#### Scenario: Bridge stays outbound-only when env is unset

- **WHEN** `WHATSAPP_INBOUND_WEBHOOK_URL` is unset
- **AND** the `whatsmeow` session receives a text message
- **THEN** the bridge does not POST any webhook
- **AND** existing `POST /api/send` and `GET /api/health` behavior is unchanged

### Requirement: The WhatsApp bridge exposes a reaction endpoint

The pinned bridge fork SHALL expose `POST /api/react { message_id, chat_jid, emoji }`. The endpoint SHALL send a WhatsApp reaction (via the `whatsmeow` reaction API) targeting `(chat_jid, message_id)` with the given `emoji`. The response envelope SHALL mirror the existing `POST /api/send` shape: `{ "success": true, "message": "..." }` on success, `{ "success": false, "message": "<reason>" }` (or 4xx) on failure. The endpoint SHALL be addressable on the same `127.0.0.1:8092` HTTP listener the existing endpoints use.

#### Scenario: React endpoint stamps an emoji on the target message

- **WHEN** the orchestrator calls `POST /api/react` with `message_id=M1`, `chat_jid=<group>`, `emoji=▶️`
- **AND** the bridge is paired and connected
- **THEN** a WhatsApp reaction ▶️ appears on message `M1` in `<group>`
- **AND** the bridge responds 200 with `{ "success": true, "message": "..." }`

#### Scenario: React fails when bridge is disconnected

- **WHEN** the orchestrator calls `POST /api/react`
- **AND** the bridge is paired but currently disconnected from WhatsApp
- **THEN** the bridge responds with `{ "success": false, "message": "<reason>" }`
- **AND** the response status is 4xx or 5xx as appropriate

### Requirement: The orchestrator dedupes inbound messages by `message_id`

The orchestrator SHALL maintain an in-process, fixed-size LRU of recently-seen `message_id` values (default size 256, overridable via `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE`). On webhook receipt: if the incoming `message_id` is present in the LRU, the handler SHALL respond `200 OK` and SHALL NOT invoke the skill router or any WhatsApp side-effect; if absent, the handler SHALL insert it before dispatching. The LRU SHALL NOT be persisted across orchestrator restarts.

#### Scenario: Duplicate webhook for the same message_id does not dispatch twice

- **WHEN** the bridge POSTs an inbound message with `message_id=M1` to `POST /whatsapp/inbound`
- **AND** the orchestrator dispatches successfully and responds 200
- **AND** the bridge then re-POSTs the same `message_id=M1` (e.g., a retry triggered by a slow network)
- **THEN** the orchestrator responds 200 OK on the second POST
- **AND** does not invoke the skill router a second time
- **AND** does not send a second reaction
- **AND** logs the event at debug level with kind `whatsapp_inbound_dropped` and reason `dedup_hit`

#### Scenario: LRU is in-memory only

- **WHEN** the orchestrator process is restarted
- **AND** a previously-seen `message_id` arrives via webhook after restart
- **THEN** the orchestrator MAY dispatch again (LRU was wiped); behavior is bounded by tool idempotency (`stop` is no-op, `play_*` is last-write-wins)

### Requirement: Successful dispatch is acknowledged with a ▶️ reaction on the originating message

After a WhatsApp-originated command dispatches successfully (any tool returning a successful envelope), the orchestrator SHALL call `BridgeClient::react(message_id, "▶️")` against the bridge's `POST /api/react` endpoint, targeting the original chat and message. Reaction failures SHALL NOT propagate to the dispatch result and SHALL surface as a new typed error `whatsapp_react_failed` logged at warn level; the dispatch is still considered successful because the kitchen-side audio side-effects fired.

#### Scenario: Successful playback command emits a ▶️ reaction

- **WHEN** a WhatsApp-originated `play radio 4` dispatches successfully
- **THEN** the orchestrator POSTs `/api/react` with `emoji=▶️`, `message_id` and `chat_jid` from the inbound payload
- **AND** the kitchen speaker emits its normal canned ack + Piper TTS confirmation

#### Scenario: Reaction failure is logged but does not change the dispatch outcome

- **WHEN** the bridge is reachable but `POST /api/react` returns 5xx
- **THEN** the orchestrator logs `whatsapp_react_failed` at warn level
- **AND** the dispatch is still recorded as successful
- **AND** the kitchen-side audio side-effects still fired

### Requirement: Picker failure or tool error is acknowledged with a ❌ reaction

When a WhatsApp-originated command results in a picker failure (no tool selected) or a tool error (any non-success envelope), the orchestrator SHALL call `BridgeClient::react(message_id, "❌")` against the bridge. The existing spoken refusal/error path (Piper TTS in the kitchen) SHALL fire unchanged — the ❌ react is added in addition to it, not in place of it.

#### Scenario: Picker cannot select a tool

- **WHEN** a WhatsApp-originated message arrives whose text does not match any skill claim and the picker returns no tool
- **THEN** the orchestrator emits a ❌ reaction on the originating message
- **AND** the kitchen-side spoken refusal fires (if the voice path would have spoken one)
- **AND** the orchestrator responds 200 OK to the webhook

#### Scenario: Tool execution fails

- **WHEN** a WhatsApp-originated `play radio 4` is dispatched but the resolver returns an error
- **THEN** the orchestrator emits a ❌ reaction
- **AND** the kitchen-side spoken error message fires as it would for voice
- **AND** the orchestrator responds 200 OK to the webhook (the *bridge* delivery succeeded; the dispatch outcome is captured separately)

### Requirement: Prose-output tools also send their spoken text back as a WhatsApp reply

When a WhatsApp-originated command dispatches a tool whose primary output is prose (the result envelope contains a "spoken_text" / prose payload that the TTS layer would speak), the orchestrator SHALL, in addition to the ▶️ reaction, send the same prose back to the originating chat via the existing `POST /api/send` endpoint. The TTS path in the kitchen SHALL remain unchanged. Tools whose primary effect is non-prose (playback control, volume changes, music start/stop) SHALL receive only the ▶️ reaction.

#### Scenario: now_playing replies with the spoken text in WhatsApp

- **WHEN** a WhatsApp-originated message "what's playing?" dispatches the `now_playing` tool
- **AND** the tool result includes a prose `spoken_text` (e.g., "Radio 4, PM with Evan Davis")
- **THEN** the kitchen Piper TTS speaks "Radio 4, PM with Evan Davis"
- **AND** the orchestrator POSTs `/api/send` to the originating `chat_jid` with the same text
- **AND** the orchestrator stamps ▶️ on the originating message

#### Scenario: Playback verb does not generate a WA prose reply

- **WHEN** a WhatsApp-originated message "play radio 4" dispatches `play_live_radio` successfully
- **THEN** the orchestrator stamps ▶️ on the originating message
- **AND** does NOT call `POST /api/send` to echo the spoken confirmation

#### Scenario: Prose-reply send failure does not affect dispatch outcome

- **WHEN** the prose `/api/send` returns 5xx after a successful dispatch
- **THEN** the orchestrator logs `whatsapp_send_failed` at warn level
- **AND** the dispatch is still recorded as successful
- **AND** the kitchen TTS already spoke the prose

### Requirement: Authorisation is by group-JID allowlist only

The orchestrator SHALL NOT inspect `sender_jid` for authorisation. Any sender posting into the allowlisted group is authorised to drive Radiobox on that host. The `sender_jid` SHALL be carried in logs and the activations record for traceability, but SHALL NOT gate dispatch.

#### Scenario: Any sender in the allowlisted group is authorised

- **WHEN** an inbound message arrives from `chat_jid=<configured-jid>` with `sender_jid=<any-phone>`
- **THEN** the orchestrator dispatches normally
- **AND** the activations row records `sender_jid` for traceability

### Requirement: The orchestrator surfaces inbound configuration in `/health`

The `whatsapp` block of `GET /health` SHALL include `control_group_jid` (the configured JID, or empty string), `inbound_listener` (true when the orchestrator build wires `POST /whatsapp/inbound`), and `inbound_last_seen_at` (ISO8601 timestamp of the most recent webhook receipt, or null if none received since last restart). A misconfigured `control_group_jid` SHALL NOT cause `/health` to report unhealthy — the bridge has no `list_chats` HTTP endpoint and the orchestrator cannot validate JIDs at startup; a wrong value surfaces on first inbound (dropped + logged).

#### Scenario: /health reports the configured control JID

- **WHEN** `RADIOBOX_CONTROL_GROUP_JID` is set to `<jid>@g.us` on the orchestrator
- **AND** `GET /health` is invoked
- **THEN** the response body's `whatsapp.control_group_jid` equals `<jid>@g.us`
- **AND** `whatsapp.inbound_listener` equals `true`

#### Scenario: /health updates inbound_last_seen_at after a webhook

- **WHEN** the bridge POSTs an inbound message at `T1` and the orchestrator processes it (dispatched or dropped)
- **AND** `GET /health` is then invoked at `T2 > T1`
- **THEN** `whatsapp.inbound_last_seen_at` equals `T1` (or the closest timestamp the orchestrator recorded for that delivery)

### Requirement: Per-host configuration mirrors the shopping-list precedent

The orchestrator SHALL read its control group from the environment variable `RADIOBOX_CONTROL_GROUP_JID`. The variable SHALL be plumbed through the same Quadlet env-file mechanism that `RADIOBOX_SHOPPING_LIST_GROUP_JID` uses today, and SHALL be set independently on Pi (prod group JID) and UTM (dev group JID). The bridge SHALL receive `WHATSAPP_INBOUND_WEBHOOK_URL` via its own Quadlet env file pointing at the host-local orchestrator (`http://127.0.0.1:<orch_port>/whatsapp/inbound`), and SHALL work on both Pi and UTM with the same value because both use host networking.

#### Scenario: Pi and UTM run with distinct control JIDs

- **WHEN** Pi has `RADIOBOX_CONTROL_GROUP_JID=<prod-jid>` and UTM has `RADIOBOX_CONTROL_GROUP_JID=<dev-jid>`
- **AND** a message arrives in the prod WhatsApp group
- **THEN** only the Pi orchestrator dispatches it
- **AND** the UTM orchestrator drops it as `chat_jid_mismatch`

