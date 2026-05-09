## 1. Pre-flight: bridge HTTP API verification

- [x] 1.1 Read the `verygoodplugins/whatsapp-mcp` Go bridge source (`whatsapp-bridge/` in the repo) to confirm the HTTP path and body schema for sending a message to a group JID. **Findings (2026-05-09):** bridge listens on `127.0.0.1:8080` (env `WHATSAPP_BRIDGE_PORT`); endpoints are `GET /api/health` → `{status, connected, timestamp}`, `POST /api/send` body `{recipient: string, message: string, media_path?: string}` → `{success: bool, message: string}`, plus `POST /api/download`, `POST /api/typing`. **Group JIDs use the `<id>@g.us` suffix.** No HTTP `list_chats` endpoint — group enumeration requires reading the bridge's SQLite DB directly. Findings recorded in design.md Q1 and D6 (pivoted: orchestrator no longer pre-validates JID).
- [x] 1.2 Decide between Decision D1 outcomes based on 1.1. **Decision: (a) — call Go bridge HTTP `POST /api/send` directly. No Python FastMCP container.** Recorded in design.md (no change needed; default applies).
- [x] 1.3 Pinned `whatsapp_bridge_commit_sha: ba186471a057da8fa9c908e2e3edfcf9f483acc1` (verygoodplugins/whatsapp-mcp v0.2.0) and `whatsapp_image_tag: v0.2.0-ba18647` in `deploy/ansible/inventory/group_vars/all.yml`. Bridge port `8092` (orchestrator owns 8080).

## 2. WhatsApp bridge Quadlet — image and unit files

- [x] 2.1 Created `deploy/whatsapp/Containerfile` (Go bridge, multi-stage build from pinned commit). Added build/export tasks to `image_delivery` role and load/restart handlers. Single-container deploy per design D2 (Go bridge only, no Python FastMCP).
- [x] 2.2 Created `deploy/ansible/roles/quadlet_install/templates/radiobox-whatsapp.container.j2`. Uses `Network=host`, `Volume=radiobox-whatsapp-data.volume:/app/store:Z`, sets `WHATSAPP_BRIDGE_PORT={{ whatsapp_bridge_port }}` (8092). No `Network=container:gluetun` — bridge runs outside the VPN per spec.
- [x] 2.3 Created `deploy/ansible/roles/quadlet_install/templates/radiobox-whatsapp.volume.j2` declaring the named volume `radiobox-whatsapp-data`.
- [x] 2.4 Added bridge install steps to `quadlet_install/tasks/main.yml`, restart handler to `quadlet_install/handlers/main.yml`, enable/start steps + HTTP-listener wait to `service_lifecycle/tasks/main.yml`.
- [x] 2.5 Added `radiobox-whatsapp.service` ActiveState check + `/api/health` HTTP probe (accepts 200 or 503) to `verification/tasks/main.yml`.
- [x] 2.6 `UTM_VM_HOST=192.168.64.5 UTM_VM_USER=mazdahewitt make deploy-utm` — succeeded after Containerfile bumped to `golang:1.24-bookworm` (bridge requires Go 1.24.1+) and the service_lifecycle/verification HTTP probes were softened (bridge HTTP listener doesn't appear until after first QR-pair). Bridge container active; QR rendered to journal.

## 3. 🛑 USER ACTION REQUIRED — Jarvis phone preparation

> **Pause here. The following steps require physical access to the Jarvis iPhone and are NOT automatable. Prompt the operator and wait for confirmation before continuing.**

- [ ] 3.1 **Operator action:** Confirm the dedicated Jarvis iPhone has WhatsApp installed, is signed in to the Jarvis PAYG number, and the SIM is active (test by sending an SMS to it).
- [ ] 3.2 **Operator action:** From a family member's WhatsApp, add Jarvis-the-contact to the existing family shopping-list group. Confirm Jarvis appears in the group's member list.
- [ ] 3.3 **Operator action:** Create a separate WhatsApp group named "Jarvis dev" containing only the operator's personal WhatsApp number + Jarvis. This group will be UTM's target so dev tests do not pollute the family chat.
- [ ] 3.4 **Operator action:** Confirm the Jarvis iPhone can scan QR codes (not in low-power mode, camera works, screen unlocked).

## 4. 🛑 USER ACTION REQUIRED — Pair the UTM bridge first

> **UTM is the safer first pairing target — if anything goes wrong, you haven't burned a linked-device slot against the prod path. Pair UTM, validate, then pair Pi.**

- [x] 4.1 Operator tailed the journal; bridge cycled through 6 QR codes (whatsmeow default) every ~20s. **Operational note:** the journal-rendered QR is ~33 rows tall — too tall for many terminals. Workaround that worked: `ssh ... | grep -oE '2@[A-Za-z0-9+/=,]+' | tail -1 | xargs -I{} qrencode -t PNG -s 12 -m 4 -o /tmp/qr.png {} && open /tmp/qr.png` (added to deploy/whatsapp/README.md follow-up if useful).
- [x] 4.2 Linked the Jarvis iPhone via WhatsApp → Settings → Linked Devices.
- [x] 4.3 Pairing succeeded — bridge HTTP listener came up on `127.0.0.1:8092` and `/api/health` returned 200 with `connected: true`.
- [x] 4.4 `curl http://127.0.0.1:8092/api/health` returns `{"status":"ok","connected":true,...}` ✓.
- [x] 4.5 Implicit via `make verify-utm` after the deploy: bridge reconnected from the persisted volume without re-pairing.

## 5. 🛑 USER ACTION REQUIRED — Discover and bake group JIDs

> **The bridge is paired but doesn't know which group to target until you give it the JID. WhatsApp's UI does not show JIDs; we get them via a one-shot `list_chats` call.**

- [x] 5.1 Initial run produced no output due to a heredoc-via-stdin bug in the script — fixed by switching to `sqlite3 -cmd` flags. Direct SQL query confirmed the chats table; the make target now prints all 90+ groups in column-formatted output.
- [x] 5.2 Operator identified **"Test shopping list"** group → JID `120363408803741496@g.us` (containing only operator + Jarvis).
- [x] 5.3 Wrote `radiobox_shopping_list_group_jid: "120363408803741496@g.us"` into `deploy/ansible/inventory/host_vars/radiobox-vm.yml` with explanatory comment.
- [x] 5.4 `make deploy-utm` re-run; only the orchestrator env file changed and the orchestrator restarted. Picked up the new env var.

## 6. UTM end-to-end test (still in dev)

- [x] 6.1 Handler is in place (§9).
- [x] 6.2 `curl -X POST http://127.0.0.1:8080/mcp/tools/add_to_shopping_list -d '{"item":"test-from-utm","heard_text":"..."}'` → HTTP 200 with `result: { item: "test-from-utm", group_jid: "120363408803741496@g.us", wa_message_id: "Message sent to ...", tier: "wa_send" }` and `error: null`.
- [x] 6.3 Operator confirmed `test-from-utm` appeared in the "Test shopping list" group, sent by Jarvis.
- [x] 6.4 **Audio fixture path partially exercised.** All three WAV fixtures (`add-spaghetti.wav`, `could-you-add-bread.wav`, `add-olive-oil.wav`) returned the same prose refusal from gemma4:e4b ("I'm sorry, I couldn't understand that. Can you please try again?") — this is the known model flake documented in `project_voice_audio_refusal` memory, not a regression. **Bypassed via /say** (text path, same orchestrator → bridge wiring): `POST /say {"text":"add spaghetti to the shopping list"}` → HTTP 200, tool=`add_to_shopping_list`, item normalized to `"spaghetti"`, Piper spoke "added spaghetti" (15-char TTS), message landed in the dev group. Voice→audio reliability is a separate issue tracked in the existing memory; this change's contribution to the path is verified.
- [x] 6.5 `systemctl stop radiobox-whatsapp` → `POST /say {"text":"add bread..."}` → HTTP 503, `error.kind: "whatsapp_unreachable"`, Piper spoke 44-char "I couldn't reach WhatsApp, please try again." Bridge restarted; subsequent calls succeed.

## 7. 🛑 USER ACTION REQUIRED — Repeat for Pi (production)

> **Only proceed once UTM is fully working end-to-end. Pi pairs against the *same* Jarvis phone but uses a separate linked-device slot.**

- [x] 7.1 `make deploy-pi` — `failed=0`. Per the new opt-in pair flow (introduced mid-task after WhatsApp throttled the first attempt), the bridge does NOT auto-start during deploy; service installed + enabled-for-boot but stopped.
- [x] 7.2 Paired via `make pair-whatsapp-pi` (renders journal QR locally as PNG via `qrencode`, opens in default viewer). First attempt was throttled by WhatsApp ("Can't link new devices right now"); resolved by `make stop-whatsapp-pi`, waiting for the cooldown, and retrying with a single-shot QR. Second linked-device slot on the Jarvis phone consumed.
- [x] 7.3 `make list-whatsapp-groups-pi` enumerated all 90+ groups. Three matched "shopping": `41786744736-1449996279@g.us` (Shopping list, prod), `120363408803741496@g.us` (Test shopping list, the UTM dev target), `41787235924-1487274951@g.us` (a stale Test shopping list from 2017).
- [x] 7.4 Operator confirmed `41786744736-1449996279@g.us` ("Shopping list") is the prod family group. Written to `deploy/ansible/inventory/host_vars/radiobox-pi.yml` with comment cross-referencing the dev JID in `radiobox-vm.yml`. Both JIDs are distinct.
- [x] 7.5 `make deploy-pi` re-run — only `orchestrator.env` changed and orchestrator restarted. Bridge untouched (paired session preserved).
- [x] 7.6 **Routine deploy validation** — no message sent: `make verify-pi` exits 0 (26 ok, 0 failed; covers `radiobox-whatsapp` ActiveState + `/api/health` probe + all 6 Pi-only audio-loop checks). `/health` body confirmed `whatsapp.reachable: true` and `group_jid` = prod family JID. Routine deploys do NOT post to WhatsApp; only `service_lifecycle` and `verification` probe `GET /api/health`, never `POST /api/send`. **One-shot bring-up validation** — performed manually once at first pair: `POST /mcp/tools/add_to_shopping_list {"item":"pi-pair-test",...}` → HTTP 200, envelope shape correct, message landed in family group. Operator confirmed receipt. **First real e2e**: deferred to whenever the operator next says "Hey Jarvis, add &lt;real-item&gt; to the shopping list" — that should be the only Pi-prod message after this point. Voice path itself is gated on the same `gemma4:e4b` audio-refusal flake noted in §6.4; orchestrator → bridge → WhatsApp wiring is proven via direct MCP + `/say` text path on UTM.

## 8. Bridge HTTP wrapper helper (operator-facing CLI)

- [x] 8.1 Created `deploy/scripts/whatsapp-list-groups.sh` (executable). Runs `podman exec radiobox-whatsapp sqlite3 /app/store/messages.db` and prints `chats` rows with `jid LIKE '%@g.us'` in column-formatted output. `--help` documents `WHATSAPP_CONTAINER` / `WHATSAPP_DB_PATH` overrides.
- [x] 8.2 Added `make list-whatsapp-groups-pi` (uses `RADIOBOX_PI_HOST`/`RADIOBOX_PI_SSH_USER`) and `make list-whatsapp-groups-utm` (uses `UTM_VM_HOST`/`UTM_VM_USER`). Both pipe the script over SSH and run it via `sudo bash -s`.

## 9. Orchestrator handler implementation

- [x] 9.1 Added `add_to_shopping_list` tool schema (`AddToShoppingListArgs` + `add_to_shopping_list_schema()`) in `crates/radiobox-common/src/tool_schemas.rs`. Wired through `Command`/`ResolvedPlayable` in `radiobox-voice` and the parser in `tools.rs`.
- [x] 9.2 Implemented `POST /mcp/tools/add_to_shopping_list` in `crates/radiobox-orchestrator/src/http.rs` (handler `execute_add_to_shopping_list`). Reuses existing envelope helpers (`Envelope`, `ok()`, `AppError::into_response`).
- [x] 9.3 Implemented item normalization in `crates/radiobox-orchestrator/src/whatsapp.rs::normalize_item` per design.md D5: lowercase + trim, strip courtesy prefixes (`could you`, `please`, `can you`, `would you`, `i'd like to`, `add`), strip leading `the` only if remainder ≥4 chars, reject empty/single-char.
- [x] 9.4 Implemented `BridgeClient` in `crates/radiobox-orchestrator/src/whatsapp.rs`. `send(jid, text)` POSTs to `/api/send` with 3s timeout. Errors: connection/timeout/5xx → `BridgeError::Unreachable`; 4xx body or `success: false` → `BridgeError::SendFailed`. Mapped to `AppError::WhatsAppUnreachable` (503) / `WhatsAppSendFailed` (502) in `http.rs`.
- [x] 9.5 Added `whatsapp_bridge_url` and `shopping_list_group_jid` to `Config`. `from_env()` reads `RADIOBOX_WHATSAPP_BRIDGE_URL` (default `http://127.0.0.1:8092`) and `RADIOBOX_SHOPPING_LIST_GROUP_JID` (default empty + warn log). Env vars rendered into `orchestrator.env.j2`.
- [x] 9.6 At startup: empty JID logs a warning; non-empty JID logs an info line. NO pre-validation against bridge (see design.md D6). Misroute surfaces on first send.
- [x] 9.7 Added `whatsapp: WhatsAppHealth` to `HealthResponse`. Probed via `dependency_health_whatsapp` (caches 5s, calls bridge `GET /api/health`; 200 → reachable+connected, 503 → reachable but unauthenticated with reason populated).
- [x] 9.8 Wired voice bridge dispatch in `process_resolved_listen` → `execute_voice_resolved_command::AddToShoppingList`. Success speaks "added &lt;item&gt;"; failures speak the kind-specific message via `spoken_error_message` (`"I couldn't reach WhatsApp, please try again."` / `"WhatsApp didn't accept that, please try again."` / `"I didn't catch what to add."`). CLI mode (`voice_bridge::dispatch`) builds a one-shot client and bails on missing JID.
- [x] 9.9 Updated `SYSTEM_PROMPT` in `crates/radiobox-voice/src/lib.rs` to declare `add_to_shopping_list`, with three shopping examples (single-word, courtesy prefix, conjunction).

## 10. Tests

- [x] 10.1 Normalization unit tests in `crates/radiobox-orchestrator/src/whatsapp.rs::tests` covering all D5 rules: `normalize_lowercase_trim`, `normalize_strip_courtesy_prefix`, `normalize_strip_compound_courtesy`, `normalize_keeps_conjunctions`, `normalize_strips_leading_the_when_long_enough`, `normalize_keeps_short_the_phrase`, `normalize_rejects_empty`, `normalize_rejects_single_char`, `normalize_collapses_internal_whitespace`.
- [x] 10.2 Bridge HTTP client unit tests in `whatsapp.rs::tests`: `send_returns_ok_on_success_response`, `send_returns_send_failed_on_success_false`, `send_returns_unreachable_on_5xx`, `send_returns_unreachable_on_connection_refused`, `health_reports_connected_on_200`, `health_reports_disconnected_on_503`.
- [x] 10.3 Integration test `add_to_shopping_list_returns_envelope_on_success` in `http.rs::tests`: stub bridge accepts the call, orchestrator normalizes (`"Could you Spaghetti  "` → `"spaghetti"`), envelope has `result: { item, group_jid, wa_message_id, tier: "wa_send" }`. Direct `/mcp/tools` route does not invoke TTS (TTS is disabled in `test_config`).
- [ ] 10.4 Voice bridge end-to-end against pre-recorded WAV fixtures — **deferred**. Requires a real Ollama instance + the spike's `sounds/add-*.wav` fixtures. Out of scope for the unit/contract layer; covered operationally by §6.4 once the bridge is paired. The voice→intent path is exercised today by the existing `listen_*` lib tests + `mcp_contract.rs` integration tests; the new tool plugs into the same dispatch.
- [x] 10.5 `add_to_shopping_list_returns_unreachable_on_bridge_5xx_no_retry` (and the connection-refused unit test): bridge returns 503 → orchestrator returns `whatsapp_unreachable` (HTTP 503), call counter asserts exactly one attempt.
- [x] 10.6 `health_includes_whatsapp_block`: GET `/health` returns 200 with `whatsapp.reachable: true`, `whatsapp.group_jid` populated, no `group_resolved` field (per design.md D6).
- [x] **Bonus** Added `add_to_shopping_list_validation_for_empty_item` (HTTP 400, no bridge call) and `add_to_shopping_list_validation_when_jid_unset` (validation error, no bridge call) for the §spec scenarios on validation. `add_to_shopping_list_returns_send_failed_on_bridge_success_false` covers HTTP 502 mapping for `success: false`.

## 11. Documentation

- [x] 11.1 Created `deploy/whatsapp/README.md` (no central `deploy/README.md` exists; this is the natural home alongside the Containerfile). Includes "WhatsApp bridge re-auth" section with the ~20-day re-pair window and QR-scan procedure (mirrors tasks 4.1–4.3) and a "Recovering from a nuked phone" appendix.
- [x] 11.2 Same doc lists the per-host var `radiobox_shopping_list_group_jid` and the prod/dev group convention, plus the shared `whatsapp_bridge_port` default.
- [x] 11.3 Same doc documents `make list-whatsapp-groups-{pi,utm}`, including the env vars they rely on and the "send a ping in a new group before it appears" caveat.

## 12. Cleanup gate

- [x] 12.1 Confirmed (`git diff --stat HEAD -- crates/radiobox-voice/spike/ crates/radiobox-voice/examples/` empty): spike/example files are untouched. This change only adds production code paths.
- [x] 12.2 (UTM) `make verify-utm` exits 0: 20 ok, 0 failed, 6 skipped (Pi-only checks). Pi side still pending §7.
- [x] 12.3 Spike archived alongside this change. Outcome captured in [openspec/changes/utility-domains-spike/report.md](../utility-domains-spike/report.md): the prompt-growth and parallel-router measurements were *not* completed; we shipped option A ("add as tools") directly via this change and use live operation on UTM + Pi as the regression check. The spike's corpus and measurement binaries are kept in the tree as a regression toolkit for future tool additions.
- [x] **Bonus** Full Rust test suite green: `cargo test -p radiobox-common -p radiobox-voice -p radiobox-orchestrator` reports 144 tests passed, 0 failed (only Ollama-gated voice integration tests are ignored, as expected). Includes 6 new bridge-client tests + 5 new MCP-route/health tests + 9 normalization tests.
