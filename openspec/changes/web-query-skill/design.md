## Context

Every voice skill today resolves on the LAN: Pi, Studio, NAS. This change adds the first cloud call in the voice path and the first transcript text to leave the LAN. Decisions are from `.scratch/gemini-web-query-skill/README.md` (refined 2026-11-11, Maz): Gemini + Search grounding; transcript text only; English MVP; picker class + aggregator tool; ~2-sentence cap; proposal first.

## Goals / Non-Goals

**Goals:** answer open factual/current questions in about 2 spoken sentences within 6 s, or fail honestly. Keep every existing route unchanged. Make the privacy boundary testable on the wire.

**Non-Goals:** multi-turn follow-ups, caching, citations, German, and any use of Gemini by existing skills.

## Decisions

### D1. Model and API shape (checked against Google's public docs, 2026-11-15)

- **Endpoint.** The Gemini docs (`aistudio.google.com/docs/google-search`, `/docs/text-generation`; the `ai.google.dev` URLs now 301 there) document the **Interactions API**: `POST https://generativelanguage.googleapis.com/v1beta/interactions`, with headers `x-goog-api-key` and `Api-Revision: 2026-05-20`.
- **Request body:**
  ```json
  {"model": "<RADIOBOX_GEMINI_MODEL>",
   "system_instruction": "<fixed answer-style instruction>",
   "input": "<transcript text>",
   "tools": [{"type": "google_search"}],
   "generation_config": {"max_output_tokens": 120}}
  ```
  `generation_config.max_output_tokens` is set to 120. Grounding uses the `google_search` tool. The older `google_search_retrieval` is for legacy models only.
- **Response.** The answer text is in `steps[]` entries of type `model_output`, under `content[].text`. `url_citation` annotations are ignored, because citations are out of scope. `google_search_call` and `thought` steps are skipped.
- **The legacy endpoint is not used.** The current text-generation page no longer documents `models/{model}:generateContent`, so the client targets Interactions. The `Api-Revision` header is pinned in code next to the parser so a revision bump is a deliberate change.
- **Default model: `gemini-3.8-flash`.** The models page badges it stable, and the grounding page lists it as supported. `gemini-2.5-flash` (the README's suggestion) routes to `gemini-3.5-flash-lite` from 2026-12-01, so it is not used. The value can be overridden via `RADIOBOX_GEMINI_MODEL`.
- **Cost.** For Gemini 3+, grounding is billed per search query: the first 5,000 per month are free, then $14 per 1,000. A paid-tier project defaults to 1,500 per day. Household volume is far below this. A 429 is treated as a quota failure.
- **Implementation-time re-check.** Before coding, re-check the endpoint, `Api-Revision` and model id. The fixtures are captured from documented examples, not from a live call.

### D2. Privacy boundary

The request body contains exactly three things: the fixed system instruction, the turn's transcript text, and static config (model, tool, token cap). It contains no audio bytes, no turn id, no wake data, no household location, no previous turns and no now-playing state. The decision-2 property is in the spec word for word. A test asserts on the **serialised wire body** captured by a mock HTTP server, not on a client trait. Grounding on "Migros" relies on Google's own location inference from the egress IP. The Pi's location is not sent.

### D3. Network path

The orchestrator runs on the Pi as `Network=host` (`deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2`). It is in the root netns, which keeps the LAN default route per `network-isolation` ("Root namespace keeps its LAN default route…"). Only the resolver and Chromium share `Network=container:radiobox-gluetun`. So the Gemini call egresses **directly via the home router, not through gluetun/Nord**, as intended: Swiss egress gives locally relevant results, and Nord outages do not take web queries down. No `network-isolation` change is needed. The task list includes a read-only check on the Pi (`ip route get` from the orchestrator container) at deploy time.

### D4. Timeout and failure classes

The whole call is wrapped in one 6 s `tokio::time::timeout`, covering connect, TLS, response and body. Failure classes form a bounded enum:

| Class | Cause |
|---|---|
| `no_key` | key unset or empty; no request is made |
| `timeout` | the 6 s budget expired |
| `quota` | HTTP 429 |
| `http` | any other non-2xx status |
| `network` | connect or DNS error |
| `malformed` | unparseable JSON, or no `model_output` text |
| `empty` | text present but blank after trimming |

Every class speaks "I can't look that up right now." through the normal TTS path. There is no Gemma retry.

### D5. Answer bound

- The system instruction asks for at most two short spoken sentences, with no lists, markdown or URLs, in English.
- `max_output_tokens` is 120.
- Defence in depth: a local sentence trimmer keeps the first 2 sentences and strips markdown (`*`, `#`, link syntax). This guarantees the spoken bound even if the model ignores the instruction. It is unit-tested.

### D6. Routing

- **Manifest:** skill id `web-query`, `claims_via_regex: false`, `picker_advertised: true`, `aggregator_order: Some(12)`, `before: []`. This satisfies the aggregator-safety-net invariant.
  - **Slot 12, after `help` (11).** Current slots are waste-collection 9, control_lights 10 (when lights are configured), help 11 (`skills/help.rs`). 12 is the first free slot; going between lights and help would mean renumbering help. With 12 the lights-on and lights-off order snapshot tests change only by appending `web-query`. Fragment order does not decide "what can you do": the picker's negative rows send it to the aggregator fallthrough, and the web-query fragment explicitly excludes capability and command questions. The help fragment still comes before the web-query fragment in the prompt.
  - **Registration in `server.rs`:** after `WasteCollectionSkill` and the optional `ControlLightsSkill`, before `HelpSkill`. The help catalog is built from the skills registered before help, so this is what puts the "questions" category into help. In dispatch order `web-query` therefore sits between `waste-collection` and `help`; its `claim` always returns `None`.
  - **Pinned vectors after the change.** Aggregator, no lights: `[..., "maths", "waste-collection", "help", "web-query"]`. Aggregator, with lights: `[..., "waste-collection", "control_lights", "help", "web-query"]`. Dispatch, no lights: `[now-playing, playback-control, speaker-zone, bbc, spotify, reclaim-speaker, stop-everything, timer, shopping-list, weather, maths, waste-collection, web-query, help]`. Picker set: adds `web-query`.
- **Aggregator tool:** `web_query { question: string }`. The fragment says to use it only for factual or current-information questions that no other tool answers, and never for commands phrased as questions. The skill sends the **original transcript**, not the model's `question` argument. The aggregator argument is used only to confirm intent, which keeps the privacy property exact and avoids Gemma rewriting the question.
- **Picker corpus.** About 15 positive rows sourced from family phrasings: the README examples plus phrasings mined from the NAS turn audit's no-route turns. Negatives are rows for the existing classes, not for `web-query`.
- **Reconciling the "actual family phrasings" rule (maths precedent).** The five named negatives are real household commands already in the corpus or turn audit. "what's the weather" and "what can you do" are already labelled. Any negative that is not found verbatim is added only if a turn-audit transcript shows it. No synthetic synonyms are added.
- **Naming.** The picker class is the skill id, `web-query`, like `waste-collection` and `shopping-list`. `web_query` is the tool name and the span suffix only.
- **Trainer registration.** `examples/train_picker.rs` has a fixed `CLASSES` list, and `skill_for_tool` sends every unknown label to `llm_fallthrough`. `web-query` must be added to `CLASSES` and `web_query` / `web-query` to `skill_for_tool`. Without that, the new rows silently train the fallthrough class and nothing errors.
- **Routing check, two levels.**
  - **Offline, in `make test-local`:** a classifier test that loads the shipped picker weights and asserts:
    - 3 to 5 held-out positives classify as `web-query`;
    - "what's the weather", "how long left on the timer" and "when is the bin collection" classify as `weather`, `timer` and `waste-collection`;
    - "what's playing", "what can you do" and "tell me a joke" classify as `llm_fallthrough`, not `web-query`. Now-playing and help have no picker class of their own; the aggregator picks their tools.
  - **Live, not in the gate:** `corpus_routing_matrix.rs` is `#[ignore]` and needs a warm Ollama. Add rows there that the aggregator sends "what's playing" to `now_playing` and "what can you do" to `help`, and that "tell me a joke" still produces no tool call (the `speech-understanding` no-route scenario), now that `web_query` is in the tool union. Run it once by hand at implementation and record the result.

  The full existing-intent corpus must not regress, the same guard voice-help uses. `make train-picker` retrains the weights and the corpus-replay gate stays green.
- **No-route behaviour.** The teaching line and the help overview gain a single "questions" category from the shared authored list.

### D7. Span

An `orch.web_query` span carries `dur_ms`, `ok`, `attrs.failure` (D4 class, or `"none"`), `attrs.model`, `attrs.answer_len` (chars) and `attrs.route` (`picker` | `aggregator`). It carries no transcript, question or answer text. The issue called it "a `web_query` span"; it takes the `orch.` prefix because every orchestrator stage in `latency-observability` is namespaced (`orch.recv`, `orch.resolve`, `voice.asr`, …). It is an ADDED requirement, not a new bullet in "Orchestrator stages", so the archive cannot replace that requirement wholesale. This is tested in its own test binary, because tracing-capture tests are flaky alongside siblings.

### D8. Secrets

`gemini_api_key` lives in `pi.sops.yml` (and optionally `laptop_vms.sops.yml`) and is rendered into `orchestrator.env.j2` as `RADIOBOX_GEMINI_API_KEY` under `{% if gemini_api_key | default('') %}`, so an absent or empty value renders no line. If the key is absent, the deploy succeeds and the skill fails with class `no_key`. The precedent is the Shelly credentials block in the same template (absent → nothing rendered). It is not the Hue app key, which is a JSON file written by a task and a hard boot failure when missing. `RADIOBOX_GEMINI_MODEL` goes in plain group_vars.

## Risks / Trade-offs

- **Transcript egress to Google.** Mitigated by routing narrowly, testing the wire body and stating the property in the spec. The household accepted it (decision 2).
- **Misrouting commands to web_query.** A command phrased as a question could be answered with prose instead of performing the action. Mitigated by the negatives, the routing matrix and the aggregator fragment wording.
- **Latency.** Grounded calls are about 1 to 3 s typical, bounded at 6 s.
- **API drift.** The Interactions revision header and default model may change. Both are pinned in config and code, and re-checked at implementation.
- **Swiss context depends on egress IP geolocation.** Accepted; nothing is added to the prompt.

## Open Questions (for Maz's review)

- Should the VM get a key (the dev SOPS file) so the VM `/say` check exercises a real answer, or should the VM check accept the honest-failure reply?
- Should Gemini 3+ "thought" steps be disabled for latency, if the Interactions config allows it? This is to be measured during the live smoke.
- `.scratch/decision-ladder/README.md` (ready-for-human, not decided) recommends two things this change does not do: a regex claim for "what/when/who … today" question shapes (its D4), and a spoken "Searching the web…" cue that also tells the household the question is leaving the house (its D5). This change follows recorded decision 4: picker class and aggregator tool, no regex, no cue. Neither is ruled out: a regex claim would be a later MODIFIED requirement on "Commands phrased as questions stay with their skills", and the cue a new requirement tied to the deferred-ack rule. Do you want either in this change before it is implemented?
