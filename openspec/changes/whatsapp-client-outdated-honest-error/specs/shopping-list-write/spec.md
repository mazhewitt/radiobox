## MODIFIED Requirements

### Requirement: Failure to deliver is spoken back, never silent

The system SHALL NOT silently fail. When the WhatsApp bridge is unreachable, returns an error, or the configured group JID does not resolve to a chat, the system SHALL speak a failure message to the user and the response envelope SHALL carry a typed error.

#### Scenario: Bridge unreachable produces a spoken failure

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the WhatsApp bridge container is not running OR is unreachable on its configured address
- **AND** the host unpaired sentinel is absent
- **AND** the bridge's `GET /api/health` does not report `reason: "client_outdated"` (the health read fails or reports another reason)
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

### Requirement: Unpaired bridge failure is spoken as a re-pair notice

When a shopping-list add fails because the WhatsApp bridge is unreachable AND the host's unpaired sentinel (written by the bridge's paired-check on a confirmed 0-device store) is present, the system SHALL speak a re-pair notice instead of the generic unreachable reply. When the sentinel is absent and the bridge's `GET /api/health` reports `reason: "client_outdated"`, the system SHALL speak a software-update notice instead of the generic unreachable reply. The sentinel takes precedence over the bridge reason; a failed health read falls back to the generic reply. The response envelope, HTTP status and no-retry behaviour SHALL be unchanged. The system SHALL log a marker `whatsapp.failure=unpaired`, `whatsapp.failure=outdated` or `whatsapp.failure=down` on every bridge-unreachable failure.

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
- **AND** the bridge's `GET /api/health` does not report `reason: "client_outdated"` (the health read fails or reports another reason)
- **THEN** the orchestrator speaks "I couldn't reach WhatsApp, please try again"
- **AND** the orchestrator logs `whatsapp.failure=down`

#### Scenario: Bridge reports client_outdated speaks a software-update notice

- **WHEN** the user says "add spaghetti to the shopping list"
- **AND** the bridge's send fails with HTTP 500 `{"success":false,"message":"Not connected to WhatsApp"}`
- **AND** the bridge's `GET /api/health` returns 503 with `reason: "client_outdated"`
- **AND** the host unpaired sentinel is absent
- **THEN** the orchestrator speaks "WhatsApp needs a software update before I can send messages."
- **AND** the response envelope carries `error.kind: "whatsapp_unreachable"` with HTTP 503
- **AND** no retry is attempted
- **AND** the orchestrator logs `whatsapp.failure=outdated`
