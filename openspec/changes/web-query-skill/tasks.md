## 0. Pre-implementation checks

- [ ] 0.1 Re-check the Interactions endpoint, the `Api-Revision` header, the `google_search` tool shape and the default model id against Google's docs. Update design D1 if anything has drifted.
- [ ] 0.2 Mine the NAS turn audit for no-route turns that are open questions. Choose about 15 positive phrasings and confirm the five negatives exist as real household phrasings.

## 1. Gemini client (red first: mocked HTTP, no live calls in test-local)

- [ ] 1.1 RED: mock-server fixture (wiremock or an axum test server) with a documented-shape success body. Assert that the parsed answer equals the `model_output` text.
- [ ] 1.2 RED: a responder that never answers, held inside the test's own paused runtime (`tokio::time::pause`; e.g. an in-test axum handler awaiting a never-completing future, not a wiremock delay, which runs on wiremock's own runtime). Assert failure class `timeout` once virtual time passes 6 s. No real delay (CODING_STANDARDS "no wall-clock synchronisation").
- [ ] 1.3 RED: a 429 response gives `quota`. A 500 gives `http`. A connection refused gives `network`.
- [ ] 1.4 RED: malformed JSON, and JSON with no `model_output` step, give `malformed`. A blank text gives `empty`.
- [ ] 1.5 RED: an unset key gives `no_key` and the mock server sees zero requests.
- [ ] 1.6 RED (privacy): capture the serialised request body. Assert that it holds exactly `model`, `system_instruction`, `input == transcript`, `tools == [{"type":"google_search"}]` and `generation_config.max_output_tokens == 120`. Assert that no other keys are present and no audio, turn id or prior-turn text appears.
- [ ] 1.7 GREEN: implement the client (reqwest, a single 6 s timeout, the bounded failure enum).

## 2. Answer shaping

- [ ] 2.1 RED: the trimmer keeps at most 2 sentences and strips markdown and URLs. Test it on a verbose 5-sentence fixture with markdown.
- [ ] 2.2 GREEN: implement the trimmer and the system instruction.

## 3. Skill and routing

- [ ] 3.1 RED: a registry test shows the `web-query` manifest is picker-advertised, has `aggregator_order: Some(12)` (after `help` at 11) and `claim` returns `None` for every utterance. Register `WebQuerySkill` in `server.rs` and `build_test_registry_with_lights` after `WasteCollectionSkill`/`ControlLightsSkill` and before `HelpSkill`. Update the snapshot tests to the vectors in the `skill-routing` delta: `registry_aggregator_order_matches_pre_change` (`..., "waste-collection", "help", "web-query"`), `registry_aggregator_order_pins_control_lights_at_position_10` (`..., "control_lights", "help", "web-query"`), `registry_dispatch_order_matches_pre_change_order` (`..., "waste-collection", "web-query", "help"`), `registry_picker_advertised_set_matches_pre_change` (adds `web-query`). Keep `help` in every expected list. `per_skill_tool_ownership_is_exclusive` stays green.
- [ ] 3.2 RED: a dispatch test shows that every failure class speaks "I can't look that up right now." and that no Ollama call is made on the web_query path.
- [ ] 3.3 RED: the aggregator path sends the original transcript, not the tool's `question` argument. Check this against the wire body.
- [ ] 3.4 Register the class: add `web-query` to `CLASSES` and `web_query` / `web-query` to `skill_for_tool` in `examples/train_picker.rs` (unknown labels fall to `llm_fallthrough` without an error). Then add picker corpus rows (positives, plus any missing negatives from 0.2) and run `make train-picker`.
- [ ] 3.5 RED → GREEN, offline (runs in `make test-local`): a classifier test on the shipped picker weights asserts that held-out positives classify as `web-query`; "what's the weather", "how long left on the timer" and "when is the bin collection" classify as `weather`, `timer` and `waste-collection`; "what's playing", "what can you do" and "tell me a joke" classify as `llm_fallthrough`, never `web-query`. The existing-intent corpus does not regress and the corpus-replay gate stays green.
- [ ] 3.6 Live, by hand (`corpus_routing_matrix.rs` is `#[ignore]`, needs a warm Ollama): add rows that the aggregator sends "what's playing" to `now_playing` and "what can you do" to `help`, and that "tell me a joke" still produces no tool call. Run once and record the result.
- [ ] 3.7 Add the "questions" category to the authored help overview and the no-route teaching line (single source). Update the voice-help category test.

## 4. Observability

- [ ] 4.1 RED, in its own test binary: the `orch.web_query` span carries `ok`, `failure`, `model`, `answer_len` and `route`, and carries no transcript or answer text. Cover a success case and a timeout case.
- [ ] 4.2 GREEN: emit the span.

## 5. Config and deploy

- [ ] 5.1 Render `RADIOBOX_GEMINI_API_KEY` in `orchestrator.env.j2` under `{% if gemini_api_key | default('') %}`, the same shape as the Shelly credentials block in that template. Add `RADIOBOX_GEMINI_MODEL` to group_vars. Add both variables to `.env.example` (the key as a commented-out placeholder). A template test shows that an absent key and an empty key both render no line.
- [ ] 5.2 Maz adds `gemini_api_key` to `pi.sops.yml` (a human step; the agent never handles the key).

## 6. Live and VM verification

- [ ] 6.1 One env-gated live smoke (`#[ignore]`, or skipped unless `RADIOBOX_GEMINI_API_KEY` is set). Ask "what year did Switzerland join the UN". Assert a non-empty answer of 2 sentences or fewer within 6 s.
- [ ] 6.2 Run `make test-all` (local + VM). Run the VM `/say` check after `make deploy-vm`: "when does Migros close today" gives a spoken answer (or the honest-failure reply if the VM has no key, per the open question), and "what's playing" gives `now_playing`.
- [ ] 6.3 After the Pi deploy, do a read-only check that orchestrator egress uses the root-netns LAN default route, not gluetun.
