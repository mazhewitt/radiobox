## Why

The family asks general questions that need current, real-world information: "when does Migros close today", "what are the opening times of the Gemeinde", "what year did Switzerland join the UN". No skill answers them today. They fall through to the no-route teaching line, and local Gemma has no web access and unreliable recall for local or time-sensitive facts. Model memory is not the issue: the Studio is now an M5 Ultra with 96 GB. These answers need a live web search, whichever model writes them.

## What Changes

- **New capability `web-query`.** Open-ended factual and real-world questions route to a new `web_query` skill. The skill sends the transcript text to the Gemini API with Google Search grounding enabled and speaks the answer, capped at about 2 sentences.
- **First cloud dependency and first transcript egress in the voice path.** Only the **transcript text** of turns routed to `web_query` is sent to Google. Never audio, and nothing from other turns.
- **Honest failure.** If Gemini is offline, over quota, returns an error or a malformed response, or takes more than 6 s, the skill speaks "I can't look that up right now." Gemma never answers a factual or temporal question.
- **Routing.** A new picker class `web-query` (the skill id; the tool is `web_query`) gets family-phrasing corpus rows. Negative rows keep commands phrased as questions with their own skills ("what's playing", "what's the weather", "how long left on the timer", "when is the bin collection", "what can you do"). The same tool is added to the `llm_fallthrough` aggregator. There is no regex fast path.
- **English only (MVP).** The ASR is forced to English. German questions are tracked separately in `.scratch/asr-german-questions/01`.
- **Config.** The model comes from `RADIOBOX_GEMINI_MODEL`. The key comes from `RADIOBOX_GEMINI_API_KEY`, provisioned from SOPS. If the key is absent, the deploy still succeeds and the skill fails honestly.
- **Observability.** A new `orch.web_query` span records latency, `ok` and a bounded failure class. It never contains the transcript.
- **Modified specs.** `skill-routing` (picker set and aggregator order), `speech-understanding` (the canonical unresolvable example and the no-route teaching category list), and `voice-help` (overview categories). Added: `latency-observability` (`orch.web_query` stage) and `pi-deployment` (SOPS key).

## Capabilities

### New Capabilities
- `web-query`: answers open factual and current-information questions through grounded web search, with bounded spoken length, honest failure and a stated privacy property.

### Modified Capabilities
- `skill-routing`: adds `web-query` to the picker set and the aggregator order (slot 12, after `help`), registered before `HelpSkill`.
- `speech-understanding`: general-knowledge questions are no longer the canonical unresolvable utterance, and the teaching line gains a category.
- `voice-help`: the overview names a "questions" category.
- `latency-observability`: adds the `orch.web_query` stage span.
- `pi-deployment`: provisions the Gemini API key from SOPS.

## Impact

- Orchestrator: a new skill module, a Gemini HTTP client (reqwest), its manifest, and its prompt and tool fragments. The registry adds the skill to the picker and aggregator views.
- `sounds/picker_aug.csv` and the picker weights (`make train-picker`).
- Ansible: `orchestrator.env.j2` and `pi.sops.yml` / `laptop_vms.sops.yml`.
- No resolver, satellite or contract change. No network-isolation change: the orchestrator runs `Network=host` in the root netns (see design).
- Out of scope: multi-turn follow-ups, caching, citations, German, and using Gemini for any existing skill.
