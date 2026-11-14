## ADDED Requirements

### Requirement: Open factual questions are answered by grounded web search

The orchestrator SHALL provide a `web_query` skill that answers open factual and current-information questions that no other skill answers (e.g. "when does Migros close today", "what are the opening times of the Gemeinde", "what year did Switzerland join the UN") by sending the question to the Gemini API with Google Search grounding enabled and speaking the returned answer. The model SHALL be read from `RADIOBOX_GEMINI_MODEL` and the API key from `RADIOBOX_GEMINI_API_KEY`. Gemini SHALL NOT be used by any other skill.

#### Scenario: A current-information question gets a spoken answer

- **WHEN** the user asks "when does Migros close today" and the turn routes to `web_query`
- **AND** Gemini returns a grounded answer within the timeout
- **THEN** the orchestrator speaks that answer via TTS

### Requirement: Commands phrased as questions stay with their skills

Routing to `web_query` SHALL happen only via the picker class `web-query` (the skill id) or the aggregator's `web_query` tool; there SHALL NOT be a regex claim. Utterances that an existing skill serves SHALL continue to route to that skill even when phrased as questions, including at least: "what's playing" → now-playing, "what's the weather" → weather, "how long left on the timer" → timer, "when is the bin collection" → waste-collection, and "what can you do" → help.

#### Scenario: Question-shaped commands are not sent to the web

- **WHEN** the user says any of "what's playing", "what's the weather", "how long left on the timer", "when is the bin collection", or "what can you do"
- **THEN** the turn routes to its existing skill
- **AND** no request is made to the Gemini API

### Requirement: Spoken answers are bounded to about two sentences

The spoken `web_query` answer SHALL be at most two sentences, enforced by a system instruction, a `max_output_tokens` cap of about 120, and a local trim that keeps at most the first two sentences and removes markdown and URLs before TTS.

#### Scenario: A verbose response is trimmed

- **WHEN** Gemini returns five sentences with markdown formatting
- **THEN** the orchestrator speaks only the first two sentences with the markdown removed

### Requirement: Failures produce an honest spoken reply

When the API key is absent, the network is unreachable, the API returns HTTP 429 or any other error status, the response is malformed or empty, or no answer arrives within 6 seconds, the orchestrator SHALL speak "I can't look that up right now." and SHALL NOT answer the question from the local model.

#### Scenario: Timeout speaks the honest reply

- **WHEN** Gemini has not answered within 6 seconds
- **THEN** the orchestrator abandons the call and speaks "I can't look that up right now."
- **AND** no Ollama call is made for the question

#### Scenario: Quota exhaustion speaks the honest reply

- **WHEN** Gemini returns HTTP 429
- **THEN** the orchestrator speaks "I can't look that up right now."

#### Scenario: Missing key makes no request

- **WHEN** `RADIOBOX_GEMINI_API_KEY` is unset and a turn routes to `web_query`
- **THEN** no outbound request is made and the orchestrator speaks "I can't look that up right now."

### Requirement: Only the routed transcript text leaves the LAN

Only the **transcript text** of turns routed to `web_query` is sent to Google. Never audio, and nothing from other turns. This is the first transcript egress in the voice path. The outbound request SHALL contain only the transcript text, a fixed system instruction, and static configuration (model, search tool, output cap); it SHALL NOT contain audio, turn identifiers, wake data, household location, now-playing state, or text from any other turn. On the aggregator path the original transcript SHALL be sent, not a model-rewritten question.

#### Scenario: The wire body carries only the transcript

- **WHEN** a turn with transcript "what year did Switzerland join the UN" routes to `web_query`
- **THEN** the serialised request body's input equals that transcript
- **AND** the body contains no audio, no turn id, and no text from other turns

#### Scenario: Non-web turns send nothing to Google

- **WHEN** a turn routes to any skill other than `web_query`
- **THEN** no request is made to the Gemini API

### Requirement: English only

The `web_query` MVP SHALL handle questions asked in English and SHALL answer in English. German questions are out of scope until the ASR language change lands.

#### Scenario: English question gets an English answer

- **WHEN** the user asks an English question routed to `web_query`
- **THEN** the system instruction requests an English answer and the spoken reply is English
