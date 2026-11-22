# shopping-list-write Specification

## Purpose
TBD - created by archiving change shopping-list-add. Update Purpose after archive.

## Requirements

### Requirement: User can add an item to the shopping list by voice

The system SHALL accept a voice utterance of the form "add &lt;item&gt; to the shopping list" (or close grammatical variants) and post a single WhatsApp message containing the item to a per-host configured group chat. Each utterance produces exactly one WhatsApp message; the system SHALL NOT batch, deduplicate, or modify previously posted messages.

#### Scenario: Successful single-item add posts one WhatsApp message

- **WHEN** the user says "Hey Jarvis, add spaghetti to the shopping list"
- **AND** the WhatsApp bridge is reachable and authenticated
- **AND** `RADIOBOX_SHOPPING_LIST_GROUP_JID` is set to a valid group JID
- **THEN** exactly one WhatsApp message containing the text `spaghetti` is sent to the configured group within 5 seconds of the utterance ending
- **AND** the orchestrator speaks "added spaghetti" through Piper TTS
- **AND** the response envelope from `/listen` is `{ ok: true, tool: "add_to_shopping_list", result: { item: "spaghetti", group_jid: "...", wa_message_id: "...", tier: "wa_send", tts: <piper-diagnostic> }, error: null }`, where `tts` is present whenever confirmation speech was attempted

#### Scenario: Multiple sequential adds produce multiple messages

- **WHEN** the user says "add spaghetti to the shopping list" then 30 seconds later says "add olive oil to the shopping list"
- **THEN** two separate WhatsApp messages appear in the group, in chronological order, each containing exactly one item
- **AND** the orchestrator speaks confirmation for each independently
- **AND** the system does NOT attempt to combine, edit, or replace prior messages

#### Scenario: Item with conjunction is sent verbatim

- **WHEN** the user says "add spaghetti and tomatoes to the shopping list"
- **AND** the LLM extracts `item: "spaghetti and tomatoes"`
- **THEN** one WhatsApp message containing the text `spaghetti and tomatoes` is sent
- **AND** the system does NOT split the conjunction into two separate items or messages

#### Scenario: Item is normalized before sending

- **WHEN** the LLM extracts `item: "Could you Spaghetti  "` (mixed case, courtesy prefix, trailing whitespace)
- **THEN** the WhatsApp message body is `spaghetti` (lowercased, courtesy prefix stripped, whitespace trimmed)
- **AND** the spoken confirmation is "added spaghetti"

### Requirement: Failure to deliver is spoken back, never silent

The system SHALL NOT silently fail. When the WhatsApp bridge is unreachable, returns an error, or the configured group JID does not resolve to a chat, the system SHALL speak a failure message to the user and the response envelope SHALL carry a typed error.

#### Scenario: Bridge unreachable produces a spoken failure

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the WhatsApp bridge container is not running OR is unreachable on its configured address
- **AND** the host unpaired sentinel is absent
- **THEN** the orchestrator speaks "I couldn't reach WhatsApp, please try again"
- **AND** the response envelope is `{ ok: false, tool: "add_to_shopping_list", error: { kind: "whatsapp_unreachable", message: "..." } }` with HTTP 503
- **AND** no retry is attempted

#### Scenario: Bridge accepts request but WhatsApp send fails

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the bridge returns a non-success response (e.g. 4xx with a send-failed body)
- **THEN** the orchestrator speaks "WhatsApp didn't accept that, please try again"
- **AND** the response envelope carries `error.kind: "whatsapp_send_failed"` with HTTP 502

#### Scenario: Empty or unparseable item is rejected without sending

- **WHEN** the LLM emits a tool call with `item: ""` or `item: " "`
- **THEN** no WhatsApp message is sent
- **AND** the orchestrator speaks "I didn't catch what to add"
- **AND** the response envelope carries `error.kind: "validation"` with HTTP 400

### Requirement: Per-host group target is operator-configurable

The system SHALL deliver shopping-list adds to the WhatsApp group identified by the per-host `RADIOBOX_SHOPPING_LIST_GROUP_JID` environment variable. The same code path SHALL serve both Pi (production, real family group) and UTM (development, separate test group) without conditional logic. The orchestrator SHALL log the configured JID at startup so misconfig is visible in the journal. The orchestrator SHALL NOT pre-validate that the JID resolves to a group — the Go bridge's HTTP API does not expose group enumeration, so misconfig surfaces on the first send attempt instead.

#### Scenario: Pi and UTM target distinct groups via host-specific config

- **WHEN** the Pi's host_vars set `RADIOBOX_SHOPPING_LIST_GROUP_JID` to the family group JID
- **AND** the UTM's host_vars set `RADIOBOX_SHOPPING_LIST_GROUP_JID` to the Jarvis-dev test group JID
- **THEN** an "add spaghetti" utterance on the Pi posts only to the family group
- **AND** an "add spaghetti" utterance on UTM posts only to the dev group
- **AND** neither host's deploy contains a hostname-conditional branch in the orchestrator code or Quadlet template

#### Scenario: Misconfigured JID surfaces on first send, not at startup

- **WHEN** `RADIOBOX_SHOPPING_LIST_GROUP_JID` is set to a JID that does not resolve to a group chat (e.g. typo, deleted group)
- **AND** the orchestrator container starts
- **THEN** the orchestrator startup log records the configured JID value
- **AND** `GET /health` reports `whatsapp.reachable: true` with no `group_resolved` field
- **AND** the next `add_to_shopping_list` call attempts the send, the bridge returns an error, and the orchestrator returns `whatsapp_send_failed` carrying the bridge's error text in the envelope's error message
- **AND** on the voice path the orchestrator speaks "WhatsApp didn't accept that, please try again" through TTS

### Requirement: Direct MCP tool calls do not speak

The `POST /mcp/tools/add_to_shopping_list` endpoint SHALL NOT trigger TTS. Spoken confirmation is delivered only through the voice bridge endpoints (`/listen`, `/say`), matching the existing `mcp-tool-surface` rule that direct MCP tools are JSON-only.

#### Scenario: Direct MCP call posts the message but does not speak

- **WHEN** an MCP client POSTs `{ "item": "spaghetti", "heard_text": "add spaghetti" }` to `/mcp/tools/add_to_shopping_list`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** one WhatsApp message containing `spaghetti` is sent to the configured group
- **AND** the response is the standard JSON envelope
- **AND** Piper TTS is NOT invoked

### Requirement: Unpaired bridge failure is spoken as a re-pair notice

When a shopping-list add fails because the WhatsApp bridge is unreachable AND the host's unpaired sentinel (written by the bridge's paired-check on a confirmed 0-device store) is present, the system SHALL speak a re-pair notice instead of the generic unreachable reply. The response envelope, HTTP status and no-retry behaviour SHALL be unchanged. The system SHALL log a marker `whatsapp.failure=unpaired` or `whatsapp.failure=down` on every bridge-unreachable failure.

#### Scenario: Bridge unreachable while unpaired speaks a re-pair notice

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the WhatsApp bridge is unreachable
- **AND** the host unpaired sentinel is present
- **THEN** the orchestrator speaks "WhatsApp is logged out and needs re-pairing"
- **AND** the response envelope carries `error.kind: "whatsapp_unreachable"` with HTTP 503
- **AND** no retry is attempted
- **AND** the orchestrator logs `whatsapp.failure=unpaired`

#### Scenario: Bridge unreachable without the sentinel keeps the generic reply

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the WhatsApp bridge is unreachable
- **AND** the host unpaired sentinel is absent
- **THEN** the orchestrator speaks "I couldn't reach WhatsApp, please try again"
- **AND** the orchestrator logs `whatsapp.failure=down`
