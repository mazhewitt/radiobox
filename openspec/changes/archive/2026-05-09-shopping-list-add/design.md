## Context

The user wants to say *"Hey Jarvis, add spaghetti to the shopping list"* and have an item land in the family WhatsApp group. The voice path (wakeword → VAD → audio → gemma4 tool-call) already works for radio playback; this change adds one more tool and the WhatsApp delivery infrastructure behind it.

Constraints carried in from the conversation that shaped this proposal:

- **Topology** — Pi (prod) and UTM (dev, on laptop) both run the full Quadlet stack; `make deploy-pi` / `make deploy-utm` ship the same containers. Mac Studio hosts only Ollama. (per `project_radiobox` memory)
- **Identity** — Jarvis has its own dedicated phone (old iPhone + PAYG SIM). The bridge authenticates against *that* phone, not the user's personal WhatsApp. (per `project_jarvis_phone` memory)
- **Bridge choice** — `verygoodplugins/whatsapp-mcp` (active fork). Upstream `lharries/whatsapp-mcp` was abandoned April 2025; the fork is in production use elsewhere with `StreamReplaced` recovery, CI, and a recent v0.2.0 release. (per `reference_whatsapp_mcp` memory)
- **Tool exposure** — gemma4 sees only `add_to_shopping_list { item }`; `send_message` and the bridge's other 13 MCP tools are NOT surfaced to the LLM. The orchestrator wraps a single internal call.
- **Conditionality** — depends on `utility-domains-spike` recommending "add as tools." If that spike instead recommends a parallel STT router, the *triggering surface* moves to the router's grammar but the rest of this design is unchanged.

## Goals / Non-Goals

**Goals:**

- One voice utterance produces exactly one WhatsApp message in the configured group.
- Per-host config: Pi points at the real family group; UTM points at a separate Jarvis-dev test group; same code path.
- Persistent session: container restarts don't trigger re-pairing.
- Spoken confirmation on success; spoken failure when the bridge is unreachable. User is never silently misled.
- Bridge runs as a standard Quadlet — same Ansible role chain, same image-build pipeline, same operator workflow as the existing six containers.

**Non-Goals:**

- Reading the shopping list back ("what's on the list?"). Out of scope; the LLM never calls a `read` tool.
- De-duplication ("we already have spaghetti"). Each utterance is independent.
- Removing items. Out of scope.
- Multi-list ("add to the hardware list"). Single configured list per host.
- Bidirectional WhatsApp (read replies, react to family messages). Write-only.
- Media (`send_file`, `send_audio_message`). Text only.
- Migration to a sibling integration shape (Signal, SMS, Matrix). Locked to WhatsApp.

## Decisions

### D1 — Orchestrator → bridge transport

The orchestrator's `add_to_shopping_list` handler calls the **Go bridge's HTTP REST API directly** (not through the Python FastMCP layer). The Python FastMCP layer is designed for stdio use by desktop AI clients; running it in HTTP server mode is an off-default deployment shape. The Go bridge already exposes HTTP endpoints (the Python layer is just a thin wrapper over it).

```
   gemma4
     │ (function call: add_to_shopping_list { item: "spaghetti" })
     ▼
   orchestrator (Rust handler)
     │ (POST /api/send  →  Go bridge HTTP API)
     ▼
   whatsapp-mcp Go bridge container  (whatsmeow → WhatsApp Web multidevice)
     │
     ▼
   WhatsApp servers → family group chat
```

**Alternatives considered:**

- *Run Python FastMCP in HTTP mode + use MCP protocol.* More "MCP-correct" but adds a Python container and runs FastMCP in a non-default transport. Loses simplicity for protocol purity that we don't yet need.
- *Run Python FastMCP via stdio, embed in orchestrator.* Cross-container stdio is awkward; orchestrator container can't trivially exec into another container. Rejected.

**Open verification (implementation):** confirm the Go bridge's HTTP send endpoint shape (path, body schema). The README is light on this; the implementation agent should read the bridge's source. If the bridge does NOT expose a usable HTTP endpoint, fall back to running Python FastMCP in HTTP mode and have the orchestrator speak MCP — either way, the gemma4-facing tool shape (`add_to_shopping_list { item }`) and the orchestrator handler interface are unchanged.

### D2 — Single container in the Quadlet

Deploy **only the Go bridge** in the new Quadlet, not the Python FastMCP server. Reasoning follows from D1: if the orchestrator talks to the Go bridge directly, the Python layer is dead weight. Saves an image, saves a process, simplifies the systemd unit graph.

If D1's open-verification ends with "we need FastMCP HTTP mode after all," this decision flips and the Quadlet runs both processes (or a second Quadlet ships alongside).

### D3 — Tool naming and HTTP surface

`add_to_shopping_list` is registered as an HTTP tool on the existing orchestrator MCP surface (per `mcp-tool-surface` spec):

- `POST /mcp/tools/add_to_shopping_list` — body `{ "item": string, "heard_text": string }`
- Response envelope: `{ ok, tool: "add_to_shopping_list", result, error }` (matches the established pattern)
- `result` shape: `{ "item": "spaghetti", "group_jid": "...", "wa_message_id": "...", "tier": "wa_send" }` on success
- Error kinds: `validation` (400), `whatsapp_unreachable` (503), `whatsapp_send_failed` (502), `internal` (500)

Same envelope shape as `play_live_radio`/`play_audio` so MCP clients and tests have one contract to learn.

### D4 — Voice bridge confirmation

`POST /listen` and `POST /say` (the existing voice bridge) speak the confirmation:

- Success → "added &lt;item&gt;" via Piper TTS (item is variable, can't be a pre-baked WAV)
- `whatsapp_unreachable` → "I couldn't reach WhatsApp, please try again"
- `whatsapp_send_failed` → "WhatsApp didn't accept that, please try again"
- `validation` (empty/garbage item) → "I didn't catch what to add"

Direct `/mcp/tools/add_to_shopping_list` calls do NOT speak (existing rule: TTS lives on voice bridge endpoints, not on raw tool endpoints — per `mcp-tool-surface` Requirement "Direct MCP tools do not speak by default").

A future change may add a canned-WAV short-circuit (per `project_followup_canned_confirm_shortcircuit` memory) for the unchanging "added " prefix; that's deferred.

### D5 — Item normalization

Before sending, the handler normalizes `item`:

1. Lowercase, trim whitespace.
2. Strip leading courtesy prefixes the LLM might leave in: `"could you "`, `"please "`, `"can you "`.
3. Strip a leading definite article (`"the "`) only if length > 4 characters (avoids dropping "the works" → "works"; conservative).
4. Reject empty / single-character items as `validation` errors.

Normalization is conservative: do not split conjunctions (`"spaghetti and tomatoes"` is sent verbatim — that's the family's responsibility to interpret, and the spike's audio fixtures explicitly probe this behavior).

### D6 — Group JID configuration & validation

Per-host env var: `RADIOBOX_SHOPPING_LIST_GROUP_JID`. Set in the host-specific env file rendered by the existing `env_rendering` Ansible role. Pi gets the family group JID; UTM gets the dev group JID.

**Bridge HTTP surface verified (Q1 closed):** the Go bridge exposes `GET /api/health`, `POST /api/send`, `POST /api/download`, `POST /api/typing`. There is **no** HTTP `list_chats` endpoint — chat history is persisted to SQLite and only the Python FastMCP layer reads it. Consequence: the orchestrator cannot pre-validate the configured JID at startup over HTTP without also deploying the Python layer.

Pivot: drop startup-time JID validation. The orchestrator validates only that `RADIOBOX_SHOPPING_LIST_GROUP_JID` is non-empty at boot and logs the configured value (so misconfig is visible in the journal). Misrouting (typo, deleted group) surfaces on the first `add_to_shopping_list` call as `whatsapp_send_failed` with the bridge's error text spoken back. This is consistent with D10's "no retries, errors are spoken" posture and avoids cross-container SQLite coupling.

`/health` reports `whatsapp.reachable` (probed by the orchestrator hitting the bridge's `GET /api/health`) but no longer reports `whatsapp.group_resolved` — the field is removed because it cannot be cheaply computed.

For operator JID discovery (tasks 5.1/7.3), use `podman exec` into the bridge container and run `sqlite3` against the session DB. The fork's Python layer ships SQL queries we can mirror in a small operator script — see [tasks.md](tasks.md) §8.

### D7 — Bridge container session persistence

The bridge's SQLite session DB lives in a named volume `radiobox-whatsapp-data`, mounted at the bridge's session path inside the container. Without this, every container restart triggers a fresh QR scan — operationally fatal.

```
   /etc/containers/systemd/radiobox-whatsapp.volume   →  named volume declaration
   /etc/containers/systemd/radiobox-whatsapp.container → mounts the volume at
                                                          the bridge's session path
```

The volume name is host-independent; both Pi and UTM use the same name. Backups of the named volume are an ops concern (out of scope for this change).

### D8 — Auth ceremony

QR-pairing the bridge to the dedicated Jarvis iPhone is a **manual operation per host** that the implementation agent CANNOT automate. Pairing is **opt-in**: the deploy installs the Quadlet but does NOT actively start the bridge during a `make deploy-{pi,utm}` run. The bridge's `[Install] WantedBy=multi-user.target` still ensures it auto-starts on host **boot**, so a paired session resumes after a reboot without operator action.

Why opt-in: when unpaired, the bridge cycles QR codes every ~20 seconds. Each rotation probes WhatsApp's anti-abuse throttle, and the Jarvis iPhone eventually returns "Can't link new devices right now" if QRs are flapping unattended.

The bridge logs the QR as the literal string `2@<ref>,<ref>,<ref>,<ref>` to its journal (the same string the ASCII art encodes). `make pair-whatsapp-{pi,utm}` extracts the latest one, re-renders it via `qrencode` as a PNG locally, and opens it — which avoids the practical problem that the journal-rendered ASCII QR is ~33 rows tall (taller than most terminals).

Three concrete moments require human action:

1. **First deploy on Pi** — `make pair-whatsapp-pi`, scan from iPhone, verify `/api/health` returns `connected: true`.
2. **First deploy on UTM** — same with `make pair-whatsapp-utm`. Different linked-device slot, same phone.
3. **Re-pair every ~20 days** — whatsmeow sessions expire on a rolling window. Operator repeats with `make pair-…` when the bridge logs auth failure. Worth budgeting roughly 17 events/year per host.

If WhatsApp throttles a pairing attempt, `make stop-whatsapp-{pi,utm}` halts QR cycling so the throttle can clear before the next try.

These are explicit checkpoints in [tasks.md](tasks.md), labelled **🛑 USER ACTION REQUIRED**. The implementation agent will pause and prompt the operator at these points.

### D9 — Dev/prod group separation

Per `project_jarvis_phone`, both Pi and UTM authenticate as Jarvis (same WhatsApp account, two linked-device slots out of ~4). To prevent dev tests from posting into the real family chat:

- Operator creates a separate WhatsApp group at install time, e.g. *"Jarvis dev"*, containing only the operator's personal number + Jarvis. UTM's `RADIOBOX_SHOPPING_LIST_GROUP_JID` points at that group.
- Pi's `RADIOBOX_SHOPPING_LIST_GROUP_JID` points at the real family group.
- Same Ansible role, different host_var.

This is an operator-facing convention, not a code-enforced safety. The orchestrator can't tell "real family group" from "dev group" — they're both just JIDs. If the operator pastes the wrong JID into a host_var, dev posts into the family chat.

### D10 — Failure detection at startup vs at first call

The handler's startup-time JID validation (D6) catches misconfigured JIDs before the user notices. But the bridge's WhatsApp connection state can change at any time — re-auth needed, network drop, WhatsApp servers transient error.

For each call, the handler:
1. POSTs to the bridge with a 3-second timeout.
2. Treats connection refused / timeout / 5xx as `whatsapp_unreachable` (503).
3. Treats 4xx with a parsed error body as `whatsapp_send_failed` (502).
4. Logs the wa_message_id on success for traceability.

No retries. WhatsApp delivery is at-most-once from the orchestrator's perspective; if the bridge succeeded but the response was lost, a retry would post the same item twice. The user can repeat the utterance if the failure UX speaks.

## Risks / Trade-offs

- **Bridge re-auth window (~20 days)** → discoverable via the health endpoint; operator-driven mitigation. No automated remedy.
- **Dev bridge accidentally posts to prod family group** → operator convention, not code safety. Mitigated by the Jarvis-dev group convention being explicit and by host-specific env files. Worth a runtime sanity check that logs the configured JID's group *name* on startup so the operator can spot misconfig in the journal.
- **Go bridge HTTP API is undocumented "private" surface** → mitigated by pinning a specific image SHA, not `:latest`. If the bridge changes its API on upgrade, the integration breaks loudly (5xx) rather than silently misbehaving.
- **WhatsApp protocol drift breaks whatsmeow** → out of our control; this is why D1 picks the actively maintained fork.
- **gemma4 hallucinates an item** ("add the moon to the shopping list") → the system has no judgment on item validity. Family chat is the audit trail; if Jarvis adds nonsense, it's visible to everyone and the operator can re-train via system-prompt examples in a follow-up change.
- **Container nukes the named volume** → fresh QR-scan needed. Volume naming + persistence is the only thing standing between operator and a "where did my session go" moment. Volume Quadlet declaration is non-negotiable.

## Migration Plan

This is an additive change. No existing capability changes shape; no data migration; no breaking API changes. Rollback is `make deploy-pi` from a previous commit (containers redeploy without `add_to_shopping_list` in the tool list).

The only state introduced is the named volume `radiobox-whatsapp-data`. On rollback, that volume can be left in place (orphaned but harmless) or `podman volume rm` once a successor is confirmed.

## Open Questions

- **Q1: Does the Go bridge expose a usable HTTP send endpoint without going through the Python FastMCP layer?** **Closed (2026-05-09):** verified by reading [verygoodplugins/whatsapp-mcp/whatsapp-bridge/main.go](https://github.com/verygoodplugins/whatsapp-mcp/blob/main/whatsapp-bridge/main.go). Bridge exposes `GET /api/health`, `POST /api/send` (`{recipient, message}` → `{success, message}`), `POST /api/download`, `POST /api/typing` on `127.0.0.1:8080` (overridable via `WHATSAPP_BRIDGE_PORT`). No `list_chats` over HTTP — see D6 for the consequence and pivot.
- **Q2: Does the Jarvis iPhone need anything beyond WhatsApp installed and a SIM with active service?** Probably not, but the operator should verify the iPhone can receive verification SMS *before* the QR-pair ceremony — easier to fix a SIM problem off the critical path.
- **Q3: Should the bridge run with `--full-history-pair` (a verygoodplugins fork option for extended history sync at pair time)?** Probably no — we don't read history, only send. Default off; revisit if a future change wants list-readback.
