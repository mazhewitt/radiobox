## ADDED Requirements

### Requirement: The truncation check runs after the wake strip and the pre-claims

The truncation check that opens a continuation window SHALL run on a wake turn's wake-phrase-stripped transcript, and only after the deterministic pre-claims have declined it, so a pre-claimed truncated command ("stop...") routes as it does today. A transcript that strips to nothing but the marker ("hey jarvis...") SHALL take the stripped-empty path, not a continuation.

#### Scenario: A pre-claim wins over the truncation marker

- **WHEN** a wake turn transcribes to "jarvis, stop..."
- **THEN** the stop pre-claim takes it and no continuation window opens

## MODIFIED Requirements

### Requirement: Follow-up utterances are understood as a command first, then in context

A `/listen` request arriving with `source=follow_up` SHALL be understood with the outstanding clarification in scope, by the layered order the `continued-conversation` capability defines: a dismissal, then a confident complete command, then an in-context answer, else discarded. Two understanding behaviours are required of this capability:

- **Complete-command understanding**: when the transcript independently parses as a complete, unambiguous command (a full tool call with all required arguments resolved), the system SHALL understand it as that command and run it, even when it does not answer the outstanding clarification. A bare fragment that does NOT parse to a complete command SHALL NOT be treated as a class-2 command.
- **In-context answer understanding**: when the transcript is a bare answer the clarification disambiguates, the system SHALL resolve it as the action the question implied — so "Radio 4" answering "which station?" is understood as "play Radio 4" without a full command. The width of this in-context answer space follows the clarification's kind: an **open** prompt ("what would you like to play?") admits any play intent, so a bare reply the routing guardrail places with the asking skill is understood as that skill's request (for BBC, "play <reply>"); a **closed** prompt ("which station?") admits its offered candidates and the fragments they disambiguate.

A transcript that resolves to none of these (and is not a dismissal) SHALL be treated as unresolved in context and discarded, NOT routed into the general pipeline. When the conversation holds no outstanding clarification, `source=follow_up` has no special meaning and the request is handled as an ordinary utterance. When the outstanding clarification is a `Continuation` (a truncated command's held prefix), the transcript is NOT understood in context: a bare stop, dismissal or courtesy phrase is honoured, and anything else is joined to the prefix and passed to the skills router as an ordinary transcript (claims, index probe, picker, aggregator).

#### Scenario: A bare reply is understood as the implied action

- **WHEN** the outstanding clarification asked which station to play
- **AND** a `source=follow_up` request arrives transcribing to "Radio 4"
- **THEN** the system resolves it as the implied play action for Radio 4
- **AND** runs it as a turn in the same conversation

#### Scenario: A complete command is understood even when it does not answer the question

- **WHEN** the outstanding clarification is the open prompt "what would you like to play?"
- **AND** a `source=follow_up` request arrives transcribing to "play Billie Eilish on Spotify"
- **THEN** the system understands it as that complete command and runs it
- **AND** does not discard it for failing to name a BBC station

#### Scenario: A bare reply to an open prompt is understood as the asking skill's request

- **WHEN** the outstanding clarification is the open prompt "what would you like to play?"
- **AND** a `source=follow_up` request arrives transcribing to "From Our Own Correspondent."
- **THEN** the system understands it as "play From Our Own Correspondent" and runs it

#### Scenario: A follow-up transcript that is neither a command nor an answer is unresolved in context

- **WHEN** the outstanding clarification is a closed prompt that asked which station to play
- **AND** a `source=follow_up` request arrives transcribing to something that is neither a complete command, a candidate, nor a dismissal
- **THEN** the system treats it as unresolved in context
- **AND** does not route it into the general intent pipeline

#### Scenario: A continuation reply is joined and routed, not understood in context

- **WHEN** the outstanding clarification is a `Continuation` holding "put eggs on the"
- **AND** a `source=follow_up` request arrives transcribing to "shopping list."
- **THEN** the router receives "put eggs on the shopping list." and the shopping-list pre-claim takes it
