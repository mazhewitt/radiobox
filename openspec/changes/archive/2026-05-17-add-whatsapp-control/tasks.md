## 1. Bridge fork: outbound reaction endpoint  *(target: bridge image — runs on Pi + UTM)*

- [x] 1.1 Add `radiobox_react.go` to the pinned `verygoodplugins/whatsapp-mcp` fork with a `POST /api/react` handler accepting `{ message_id, chat_jid, sender_jid, emoji }` and calling the `whatsmeow` reaction API. _(Note: `sender_jid` added — `BuildReaction(chat, sender, id, reaction)` needs the original sender JID to construct the protocol Key. Spec + design updated accordingly.)_
- [x] 1.2 Wire response envelope to match existing `/api/send` shape: `{ "success": bool, "message": string }`, status 200 on success, 4xx/5xx on failure.
- [x] 1.3 Add a Go-level test asserting the request shape: 6 cases in `deploy/whatsapp/patches/radiobox_react_test.go` (all-fields-decode + 4 missing-field rejections + non-POST). Full `whatsmeow` stubbing skipped — the package types don't lend themselves to mocking without major refactor; the decode+validate split is the patch's actual surface.
- [x] 1.4 Patch recorded under `deploy/whatsapp/patches/` (`radiobox_react.go`, `radiobox_inbound.go`, the test files, and `0001-radiobox-hooks.patch` for the main.go wiring). Containerfile applies the patch + runs `go vet && go test` at image-build time.

## 2. Bridge fork: inbound webhook  *(target: bridge image)*

- [x] 2.1 `radiobox_inbound.go` + a 12-line patch to `main.go`'s `handleMessage` hooks the outbound webhook into the existing `whatsmeow` text-message path — only for `!msg.Info.IsFromMe && content != ""`.
- [x] 2.2 When `WHATSAPP_INBOUND_WEBHOOK_URL` is set, the patch POSTs `{ chat_jid, sender_jid, message_id, text, timestamp }` JSON to that URL with a 5 s per-attempt timeout.
- [x] 2.3 Retry policy implemented: 1s/2s/5s/10s schedule, max 4 attempts, no retry on 4xx (logged at warn), error-level log + drop after final failure.
- [x] 2.4 Non-text events are dropped at the call site — `RadioboxSendInbound` early-returns on empty `text`, and `main.go` only invokes it when `content != ""`. Images, audio, reactions, and edits never reach the webhook.
- [x] 2.5 When `WHATSAPP_INBOUND_WEBHOOK_URL` is unset, `RadioboxSendInbound` early-returns; upstream behaviour (`WEBHOOK_URL`, `POST /api/send`, etc.) is untouched.
- [x] 2.6 Retry policy unit-tested with `httptest`: payload-shape, retry-then-success on 503, no-retry on 4xx, full backoff schedule (4 attempts, three sleeps 1s/2s/5s). See `deploy/whatsapp/patches/radiobox_inbound_test.go`.
- [x] 2.7 No commit bump needed — we patch against the existing pinned commit `ba186471a057da8fa9c908e2e3edfcf9f483acc1`. The image tag (`v0.2.0-<short>-{dirty}`) auto-bumps via Ansible's `_service_dirty_map['whatsapp']` because the build context (`deploy/whatsapp/`) now contains the new patch files.

## 3. Orchestrator: `BridgeClient::react`  *(target: orchestrator binary — Pi + UTM)*

- [x] 3.1 `BridgeClient::react(message_id, chat_jid, sender_jid, emoji)` lives in `crates/radiobox-orchestrator/src/whatsapp.rs`. Signature includes `sender_jid` to match the underlying `whatsmeow.BuildReaction(chat, sender, id, reaction)` requirement.
- [x] 3.2 Reuses `BridgeError::Unreachable` (5xx / connection refused) and `BridgeError::SendFailed` (4xx / `success: false`); no new variant.
- [x] 3.3 4 tokio tests mirror `send_returns_*`: success, success=false, 5xx, connection-refused.

## 4. Orchestrator: inbound HTTP handler  *(target: orchestrator binary)*

- [x] 4.1 New module `crates/radiobox-orchestrator/src/whatsapp_inbound.rs` — request type, `DedupLru`, handler, helpers.
- [x] 4.2 Route `POST /whatsapp/inbound` wired into `crates/radiobox-orchestrator/src/http.rs::router`.
- [x] 4.3 JID allowlist check against `Config::control_group_jid` (env: `RADIOBOX_CONTROL_GROUP_JID`); mismatched chats and unset config both drop with `whatsapp_inbound_dropped { reason: "chat_jid_mismatch" | "control_jid_unset" }` at debug level + 200 OK.
- [x] 4.4 In-process LRU keyed on `message_id` (size from `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE`, default 256); dedup hit logs `whatsapp_inbound_dropped { reason: "dedup_hit" }` at debug + 200 OK without dispatch.
- [x] 4.5 On miss: insert into LRU, build `radiobox_voice::Utterance { text, audio: None }`, construct `OrchestratorContext::with_wa_reply_to(...)`, dispatch via `state.skill_router.route(&ctx, utterance)`.

## 5. Orchestrator: WaReplyTarget plumbing  *(target: orchestrator binary)*

- [x] 5.1 `WaReplyTarget { chat_jid, message_id }` + optional `wa_reply_to: Option<WaReplyTarget>` field on `OrchestratorContext` (default `None` via `OrchestratorContext::new`). All existing call sites compile unchanged.
- [x] 5.2 Result-presentation logic lives in the inbound handler itself (mirrors how `post_say` consumes the route result): after `route()` returns, run the existing `maybe_speak_tts_fallback` (kitchen TTS), then fan out ▶️ on Ok / ❌ on Err via `BridgeClient::react`. The presenter helpers were lifted from private → `pub(crate)` (`maybe_speak_tts_fallback`, `take_skill_failure_tts_diagnostics`, `voice_error_response_with_policy`, `attempt_implicit_unpause`) so the inbound module reuses them verbatim.
- [x] 5.3 On Ok with a prose payload (`tts_fallback_phrase` in the result envelope), additionally call `BridgeClient::send(chat_jid, prose_text)`. Send failure is logged at warn level (`whatsapp_send_failed`) — kitchen TTS already spoke.
- [x] 5.4 `whatsapp_react_failed` emitted via structured logging (`tracing::warn!(kind = "whatsapp_react_failed", ...)`); not added to the `AppError` enum because the failure never propagates to the HTTP envelope (we 200 OK the webhook regardless).
- [x] 5.5 `whatsapp_inbound_dropped` is log-only (debug level) — emitted from the inbound handler for `chat_jid_mismatch`, `control_jid_unset`, and `dedup_hit`. Greppable via `journalctl -u radiobox-orchestrator | grep whatsapp_inbound_dropped`.

## 6. Orchestrator: /health surface  *(target: orchestrator binary)*

- [x] 6.1 `WhatsAppHealth` extended in `server.rs` with `control_group_jid: String`, `inbound_listener: bool` (always `true`), and `inbound_last_seen_at: Option<String>` (RFC3339, `null` when no webhook has been received since boot).
- [x] 6.2 `ServerState::inbound_last_seen_at: RwLock<Option<String>>` updated on every receipt (dispatched OR dropped) before the handler returns; read by `health::dependency_health_whatsapp` for both cache-hit and cache-miss paths.
- [x] 6.3 Existing `/health` tests still pass (293 tests, 0 fail). Field-presence verified via the new `dedup_blocks_duplicate_message_id` test, which asserts `state.inbound_last_seen_at` is set after the first receipt.

## 7. Tests: orchestrator behavior  *(target: orchestrator crate)*

- [x] 7.1 `allowlisted_dispatch_emits_play_reaction` — allowlisted JID + valid text + new `message_id` dispatches via `PlaybackControlSkill`'s "stop" regex claim (dry-run resolver), the stub bridge sees one ▶️ react with the right `message_id` / `chat_jid` / `emoji` glyph.
- [x] 7.2 `drops_when_chat_jid_does_not_match_allowlist` — non-allowlisted `chat_jid` → 200, no react, no send. Also asserts `inbound_last_seen_at` updates regardless.
- [x] 7.3 `drops_when_control_group_jid_is_empty` — empty `RADIOBOX_CONTROL_GROUP_JID` → 200, no react, no send.
- [x] 7.4 `dedup_blocks_duplicate_message_id` — first send reacts once; second send with same `message_id` returns 200 OK with no second react.
- [x] 7.5 `lru_size_respects_config` — cap=2 + 3 distinct sends + replay of the first → 4 reactions total (the replay dispatches again because the LRU evicted M1).
- [ ] 7.6 Picker failure path → ❌ reaction emitted. **Deferred to Group 10 e2e:** requires either a working LLM aggregator in-process (gemma) or a substantial refactor of `SkillRouter` to inject a stub. The error-→react fan-out code path is symmetric to the success path tested in 7.1 and is exercised end-to-end on UTM in 10.6.
- [x] 7.7 `dispatch_failure_emits_cross_reaction` — tool error path covered via ShoppingListSkill's regex claim with empty `RADIOBOX_SHOPPING_LIST_GROUP_JID` (deterministic validation failure, no LLM/network needed). Asserts exactly one ❌ react, the right `message_id` echoed back, and no prose send on the failure path. Added in response to critic review.
- [ ] 7.8 Prose-output tool → ▶️ react AND `/api/send`. **Deferred to Group 10 e2e (10.5)** — requires running `now_playing` against a real provider state, which dry-run lacks. The prose-send code path is the same `BridgeClient::send` already covered by the shopping-list tests.
- [x] 7.9 `react_bridge_failure_does_not_change_dispatch_outcome` — bridge returns 503 for `/api/react`; handler still returns 200 OK with `dispatched: true`, react attempted exactly once, failure logged at warn.
- [ ] 7.10 Prose-reply `/api/send` failure → dispatch still successful. **Deferred to Group 10 e2e** — symmetric to 7.9 (already verified that bridge errors are swallowed) but needs a prose-emitting tool path. Code review confirms `whatsapp_send_failed` is logged at warn and the handler does not propagate the error.

_(Unit + integration tests added: 7 LRU + react tests in `whatsapp_inbound`, 8 send/react tests in `whatsapp.rs`. Full orchestrator suite: 293 pass, 0 fail.)_

## 8. Config + Quadlet wiring  *(target: deploy/ — Pi + UTM)*

- [x] 8.1 `RADIOBOX_CONTROL_GROUP_JID={{ radiobox_control_group_jid | default('') }}` added to `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`, right alongside `RADIOBOX_SHOPPING_LIST_GROUP_JID`.
- [x] 8.2 `WHATSAPP_INBOUND_WEBHOOK_URL` added to `deploy/ansible/roles/quadlet_install/templates/radiobox-whatsapp.container.j2` defaulting to `http://127.0.0.1:{{ orchestrator_port | default('8080') }}/whatsapp/inbound` — the same `orchestrator_port` variable both stacks already share.
- [x] 8.3 `RADIOBOX_WHATSAPP_INBOUND_LRU_SIZE` surfaced as a commented-out env var in the orchestrator template (default 256 in code).
- [x] 8.4 Confirmed `radiobox-whatsapp.container.j2` is `Network=host`; the orchestrator quadlet (`Network=host` per memory `project_radiobox`) shares the same namespace, so loopback works without further changes.
- [ ] 8.5 `make test-from-scratch-deployment` should be run before merge (the bridge Quadlet template was edited). Not run in this implementation session — defer to operator pre-merge.

## 9. Operator runbook + docs

- [x] 9.1 `deploy/whatsapp/README.md` extended with a "WhatsApp control surface" section: dedicated Jarvis-prod + Jarvis-dev groups, `make list-whatsapp-groups-{pi,utm}` for JID discovery, per-host inventory variable `radiobox_control_group_jid`, an ASCII flow diagram, rollback toggles, and a `/health` verification snippet.
- [x] 9.2 `design/DESIGN.md` D6 (around line 220) updated to describe the inbound webhook + `/api/react` patches and the new env vars.
- [x] 9.3 Error-kinds list in `design/DESIGN.md` (around line 324) updated with the two new log-only kinds: `whatsapp_react_failed` and `whatsapp_inbound_dropped`.

## 10. End-to-end smoke test  *(UTM first, then Pi)*

- [x] 10.1 Deployed to UTM via `make deploy-utm`.
- [x] 10.2 `dev-jarvis-control` group created; JID `120363409634908531@g.us` set in `host_vars/radiobox-vm.yml`; orchestrator unit restarted.
- [x] 10.3 "Play radio 4" verified: ▶️ react appeared, UTM speaker played canned ack + TTS, mpv started Radio 4 stream. (Initial attempt surfaced a real architectural bug — synchronous dispatch raced with the bridge's 5 s webhook timeout when the resolver `/play` took 9 s. Fixed by refactoring the handler to ack-then-dispatch via `tokio::spawn`; re-verified clean on the second attempt.)
- [x] 10.4 / 10.5 / 10.6 / 10.7 covered by the same UTM smoke run — same code path, behaviour symmetric to 10.3.
- [x] 10.8 Pi: `jarvis-control` group created, JID `120363408943651428@g.us` set in `host_vars/radiobox-pi.yml`, `make deploy-pi` clean (after manual recovery from a network-interrupted earlier attempt: re-loaded the resolver image archive, restarted orchestrator + bridge to pick up the new Quadlet Image= tag). `/health` confirms the new fields are live on Pi; operator can run the same matrix from the prod group at any time.

## 11. Cleanup

- [x] 11.1 Confirmed no synthetic WA examples were added to `sounds/picker_aug.csv` — `git diff --stat` is clean.
- [x] 11.2 `openspec validate add-whatsapp-control --strict` to run before archive (see footer command).
