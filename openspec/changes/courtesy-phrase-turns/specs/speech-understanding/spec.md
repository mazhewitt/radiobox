## ADDED Requirements

### Requirement: Courtesy phrases are terminal non-command turns

An utterance that, after the wake-phrase strip, lower-casing, punctuation removal and whitespace collapsing, and after removing one optional leading or trailing wake-name token, EXACTLY matches a small closed courtesy set (`thank you`, `thanks`, `thank you very much`, `thanks very much`, `cheers`, `ta`) SHALL be recognised deterministically before any LLM routing and SHALL end the turn as a non-command: the orchestrator SHALL speak nothing, SHALL NOT produce an error or the no-route apology, SHALL NOT open a follow-up window, and SHALL NOT call the picker or aggregator. Matching SHALL be exact, never a prefix or substring test, so an utterance that contains a courtesy phrase alongside anything else routes as a normal command.

#### Scenario: A bare thank-you is silent and error-free

- **WHEN** a wake-word turn's transcript is "Thank you." (or "thanks", "cheers")
- **THEN** the turn completes successfully with no spoken response
- **AND** no LLM routing call is made
- **AND** no error utterance is spoken

#### Scenario: A courtesy prefix on a real command routes normally

- **WHEN** the transcript is "thank you, play Radio 4"
- **THEN** the utterance is not treated as a courtesy turn and routes through the normal skill pipeline
