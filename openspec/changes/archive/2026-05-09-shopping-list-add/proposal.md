## Why

The user can already say *"Hey Jarvis, play Radio 4"* and Jarvis acts. *"Hey Jarvis, add spaghetti to the shopping list"* is the next-most-asked utterance and currently does nothing. The infrastructure is mostly there — the [utility-domains-spike](../utility-domains-spike/proposal.md) is measuring whether `add_to_shopping_list` can be added as an ordinary LLM tool without regressing the audio path, and the WhatsApp send mechanism is solved (verygoodplugins fork of `whatsapp-mcp`, per `reference_whatsapp_mcp` memory). What's missing is the orchestrator handler, the Quadlet that runs the WhatsApp bridge, and the one-time bootstrap that turns a family group chat into a JID.

This change is **conditional on the spike concluding "add as tools"** (the expected outcome). If the spike instead recommends a parallel STT router, the tool-call wiring lives on a different branch but the rest of this proposal — bridge Quadlet, handler, JID bootstrap, dev hygiene — is unchanged.

## What Changes

- **NEW Quadlet:** `whatsapp-mcp` ships as a new container in the existing Pi+UTM stack. Two-process layout per the [verygoodplugins README](https://github.com/verygoodplugins/whatsapp-mcp): Go bridge (whatsmeow → WhatsApp Web multidevice) + Python FastMCP server. Persistent named volume for the SQLite session DB so container restarts don't trigger a fresh QR scan.
- **NEW orchestrator tool handler:** `add_to_shopping_list { item: String }` — the only tool surfaced to gemma4. Internally calls `send_message(jid=$SHOPPING_LIST_GROUP_JID, text=item)` against the local whatsapp-mcp server. The LLM never sees `send_message` or any other whatsapp-mcp tool.
- **NEW per-host config:** `SHOPPING_LIST_GROUP_JID` env var on the orchestrator. Pi (prod) points at the real family group; UTM (dev) points at a separate Jarvis-dev test group. Same code, different value, set in the host-specific Quadlet env file.
- **NEW one-time bootstrap step:** documented procedure to (a) pair the bridge to the dedicated Jarvis iPhone via QR scan, (b) add Jarvis to the family group from one of the family members' phones, (c) call `list_chats` once to find the group's JID, (d) bake the JID into the host config. Runs once per host (Pi, UTM); persists in the volume thereafter.
- **NEW spec:** `shopping-list-write` capability — the user-facing behavior "Jarvis can add items to a shopping list shared with the family."
- **MODIFIED spec:** `mcp-tool-surface` — declares `add_to_shopping_list`; introduces the pattern of integrating an external (third-party) MCP server whose tools are *not* directly exposed to the LLM, only wrapped.
- **MODIFIED spec:** `pi-deployment` — adds the `whatsapp-mcp` Quadlet to the standard stack with its named volume and session-state requirements.
- **NEW Piper-spoken confirmation:** "added <item>" via the existing `spoken-response` path. (No new spec — exercises an existing capability.)
- **NEW failure UX:** if the bridge is unreachable or returns an error, the spoken response is "I couldn't reach WhatsApp" rather than the success ack — user is never silently misled.

## Capabilities

### New Capabilities

- `shopping-list-write`: Voice-initiated additions to a family shopping list, delivered as one WhatsApp message per item to a configured group chat. Scope is strictly write-only.

### Modified Capabilities

- `mcp-tool-surface`: Adds the `add_to_shopping_list` tool. Introduces a wrapped-external-MCP pattern (third-party MCP server's tools are not exposed verbatim; orchestrator wraps a subset as purpose-bound tools).
- `pi-deployment`: Adds the `whatsapp-mcp` Quadlet (Go bridge + Python FastMCP) and its persistent session-state volume to the standard deployment.

## Impact

- **Code:**
  - `crates/radiobox-orchestrator/` — new tool handler for `add_to_shopping_list`.
  - System prompt / tool declarations — one new tool entry (config B from the spike, if its measurement holds).
  - `deploy/` — new Quadlet unit(s) for `whatsapp-mcp`, named volume declaration, per-host env file extension for `SHOPPING_LIST_GROUP_JID`.
- **APIs / external surface:**
  - Internal MCP client connection from orchestrator → local `whatsapp-mcp` server.
  - WhatsApp Web protocol via the bridge — write-only (`send_message`), no inbound subscription, no media.
- **Tests / fixtures:**
  - Existing utility-corpus shopping fixtures (`add-spaghetti.wav`, `add-olive-oil.wav`, `could-you-add-bread.wav`, `add-spaghetti-and-tomatoes.wav`, `wake-add-milk.wav`) — already recorded under the spike. Audio-fixture parsing accuracy was the spike's responsibility; this change reuses those fixtures for end-to-end integration tests with a stubbed/dev WhatsApp target.
- **Deployment:**
  - One new Quadlet on Pi and UTM (mirrored stack, per `feedback_pi_mirrors_utm`).
  - One-time QR-scan ceremony per host against the dedicated Jarvis iPhone (`project_jarvis_phone`).
  - Re-pair every ~20 days when whatsmeow sessions expire — operational overhead, not a code change.
- **Dependencies:**
  - Add: `verygoodplugins/whatsapp-mcp` container image (Go bridge + Python FastMCP). No Rust crate dependencies — orchestrator talks to it via MCP over local socket/stdio.
  - Remove: none.
- **Risk:**
  - Spike concludes "parallel router" instead of "add as tools" → this proposal's tool-declaration item moves to the router's grammar; the rest is unchanged. Re-scope, don't re-write.
  - Bridge re-auth lapses unnoticed → adds delay before the user discovers the shopping list is broken. Mitigated by speaking "I couldn't reach WhatsApp" on send failure.
  - Family-group JID changes (group recreated) → silent failure; mitigated by a startup-time `list_chats` validation that the configured JID still resolves to a group.
  - Dev UTM bridge accidentally posts to the prod family group due to misconfigured env → mitigated by the dev group convention being explicit and per-host config files distinct.

## Phase

Phase 3 (on-host containers). This change adds one Quadlet to the existing stack on Pi+UTM; no Phase 4/5 capabilities required.
