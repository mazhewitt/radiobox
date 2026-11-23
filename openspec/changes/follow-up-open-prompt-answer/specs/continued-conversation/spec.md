## MODIFIED Requirements

### Requirement: A follow-up reply is resolved by a layered order, not a single candidate match

A reply captured in the follow-up window SHALL be resolved by the following order, short-circuiting at the first class that matches:

1. **Dismissal** — the reply is a rejection ("nothing", "not that", "never mind", and similar). The system SHALL close the window and run nothing.
2. **Confident complete command** — the reply independently parses as a complete, unambiguous command (a full tool call with all required arguments resolved), even if it does not answer the outstanding question. The system SHALL run it as a new turn that supersedes the outstanding clarification. This is required because a clarification prompt such as *"what would you like to play?"* is an open question whose answer space is any play intent, so a full command (e.g. "play Billie Eilish on Spotify", spoken without re-waking) is a legitimate answer and SHALL NOT be silently dropped. A classifier verdict of "unrelated" SHALL NOT be terminal: the reply SHALL still be offered to the class-2 routing guardrail, and only what that guardrail cannot route confidently SHALL be discarded.
3. **In-context fragment** — the reply is a bare answer the outstanding clarification disambiguates (e.g. "Radio 4" answering "which station?"). The system SHALL run the implied action. On an **open** prompt (e.g. *"what would you like to play?"*), a reply that is not a stop, dismissal or courtesy, and that the routing guardrail places with the skill that asked but which that skill cannot use as a bare command, IS the answer: the system SHALL re-enter the asking skill with the reply framed as that skill's request (for BBC, as if the user had said "play <reply>"). Re-entry happens only when the asking skill could not use the bare reply at all; a reply that skill already acted on and that then failed (e.g. not found) SHALL NOT be re-entered — it is voiced once under the acted-on failure rule below, never retried. A reply the guardrail confidently places with a DIFFERENT skill (e.g. "what's the weather") is a class-2 command for that skill, not an answer. A **closed** prompt gets no such re-entry: only its offered candidates and the fragments they disambiguate are answers.
4. **None of the above** — the reply does not match any class (cross-talk, unparseable, or low-confidence). The system SHALL silently DISCARD it (no dispatch to the general pipeline, no spoken response) and the window SHALL remain open until its deadline.

A reply resolved by class 2 or class 3 SHALL run as a new turn in the SAME conversation (same `session_id`) with a freshly bumped epoch. The false-trigger guard for the open no-wake microphone is that only a dismissal, a confident complete command, or a known in-context answer is acted on; everything else is discarded by class 4.

A class-2 command that cannot be routed to a definite action — the system cannot confidently determine which handler should take it — SHALL be DISCARDED rather than escalated to the general "unclear intent" fallback path that a wake-initiated turn would receive. An utterance captured in the no-wake window without a wake word SHALL clear a higher certainty bar than a wake-initiated one (which carried the user's explicit wake word as evidence they addressed the device); when that bar is not met, the system SHALL stay silent rather than guess.

A reply the system ACTED ON — treated as an open prompt's answer, or confidently routed to a handler — SHALL NOT fail silently. If the handler then fails (it produces no complete action, or the requested content is not found), the system SHALL speak a failure ("Sorry, I couldn't find that.", unless the handler already voiced its own failure) and close the window. Only a reply the system cannot place (the routing guardrail is unsure, or it is cross-talk) stays a silent discard with the window held open.

#### Scenario: An in-context fragment resolves and runs

- **WHEN** the follow-up window is open with a pending clarification (e.g. "which station?")
- **AND** the user replies with a bare answer it disambiguates ("Radio 4")
- **THEN** the reply is run as a new turn in the same conversation with a bumped epoch
- **AND** the requested action is performed (Radio 4 plays)

#### Scenario: A confident off-topic command runs instead of being dropped

- **WHEN** the follow-up window is open after a BBC failure with the open prompt "what would you like to play?"
- **AND** the user says, without re-waking, "play Billie Eilish on Spotify" — a complete command that does not answer a BBC-station question
- **THEN** the system runs it as a new turn that supersedes the outstanding clarification
- **AND** the command is performed (Billie Eilish plays on Spotify)
- **AND** it is NOT silently discarded

#### Scenario: An explicit dismissal closes the window

- **WHEN** the follow-up window is open
- **AND** the user replies with a dismissal ("nothing" / "not that")
- **THEN** the system closes the window and runs nothing
- **AND** acknowledges that it heard the dismissal (a brief ack), distinct from a silent timeout

#### Scenario: A command that cannot be confidently routed is dropped, not guessed

- **WHEN** the follow-up window is open and a captured utterance looks command-like but cannot be confidently routed to a handler
- **THEN** the system discards it
- **AND** does NOT escalate it to the general "unclear intent" fallback a wake-initiated turn would receive
- **AND** produces no spoken response

#### Scenario: Out-of-context cross-talk is discarded

- **WHEN** the follow-up window is open with a pending clarification
- **AND** the captured audio matches no class — it is neither a dismissal, a complete command, nor an in-context answer (e.g. background TV chatter)
- **THEN** the system discards the capture without dispatching it
- **AND** no spoken response is produced
- **AND** the window remains open until its deadline

#### Scenario: Cross-talk before a real answer does not close the window or burn the round

- **WHEN** the follow-up window is open and a captured utterance matches no class (cross-talk) and is discarded
- **AND** the user then speaks a valid in-context answer before the deadline
- **THEN** the window was still open for the valid answer (the discard did not close it)
- **AND** the valid answer resolves and runs
- **AND** the discard did not consume the conversation's one allowed follow-up round

#### Scenario: A stop command during the window stops playback rather than being dismissed

- **WHEN** the follow-up window is open and prior playback is active (e.g. ducked underneath)
- **AND** the user says "stop"
- **THEN** the playback stays silent: the orchestrator records the stop (`PlaybackIntent` becomes `UserStopped`), so the ducked playback is not resumed when the window closes; it sends no separate stop to the resolver or Spotify, and the stream stays paused
- **AND** closes the follow-up window
- **AND** "stop" is not treated as a mere window dismissal that leaves playback running

#### Scenario: The window closes silently on deadline expiry

- **WHEN** the follow-up window reaches its deadline with no reply that matches any class
- **THEN** the window closes and the conversation returns to idle
- **AND** the closure is silent (no TTS, no chime), distinct from the acknowledged close of an explicit dismissal

#### Scenario: A real command the classifier mislabels as unrelated still runs

- **WHEN** the follow-up window is open with a yes/no offer ("want one you haven't heard?")
- **AND** the user says, without re-waking, "what's the weather" — a real command
- **AND** the classifier returns a verdict of "unrelated"
- **THEN** the reply is still routed through the class-2 routing guardrail
- **AND** because the guardrail confidently routes it, it runs as a new turn in the same conversation
- **AND** the follow-up window closes

#### Scenario: A bare answer to an open prompt plays it

- **WHEN** the follow-up window is open after a BBC failure with the open prompt "what would you like to play?"
- **AND** the user replies, without re-waking, "From Our Own Correspondent." — a programme name with no verb
- **THEN** the system re-enters the BBC handler as if the user had said "play From Our Own Correspondent"
- **AND** the programme plays as a new turn in the same conversation
- **AND** the follow-up window closes

#### Scenario: An answer that cannot be found is voiced

- **WHEN** the follow-up window is open with the open prompt "what would you like to play?"
- **AND** the user replies with a name the system acts on but cannot find or cannot turn into a complete action
- **THEN** the system speaks a failure ("Sorry, I couldn't find that.", or the handler's own not-found wording)
- **AND** the follow-up window closes

#### Scenario: An answer the handler already acted on is not retried

- **WHEN** the follow-up window is open with the open prompt "what would you like to play?"
- **AND** the user replies with a bare name the BBC handler acts on directly, and the content is not found
- **THEN** the system does NOT re-enter the handler with "play <reply>"
- **AND** the content is looked up once and the failure is spoken once
- **AND** the follow-up window closes

#### Scenario: A closed prompt does not take a bare non-candidate as its answer

- **WHEN** the follow-up window is open with a closed prompt ("which station?")
- **AND** the user replies with a bare fragment that is not one of the offered candidates
- **THEN** the system does NOT re-enter the asking handler with the fragment as its request

### Requirement: A continued conversation is capped at one follow-up round

A conversation SHALL carry at most ONE context-carried follow-up turn beyond the original. A turn that arrived via the follow-up window SHALL NOT itself open a further follow-up window, even if its outcome would otherwise offer one. This one-hop cap SHALL be enforced both where the window is offered (the round count is already exhausted) and where the reply is dispatched (a follow-up-sourced turn never re-arms the window). General multi-turn dialogue and topic-spanning follow-ups are out of scope.

Only a follow-up turn that actually RESOLVES (a dismissal, a command, or an in-context answer that runs) consumes the one allowed round. A capture that is discarded (cross-talk, unparseable, or an unroutable command) SHALL NOT consume the round — the window remains open for a genuine reply until its deadline.

#### Scenario: A follow-up turn does not chain a second window

- **WHEN** a follow-up reply resolves and runs as a turn
- **AND** that turn's outcome would, on an original turn, offer a follow-up window
- **THEN** no second follow-up window opens
- **AND** the system returns to wake-listening

#### Scenario: A second consecutive failure does not re-prompt

- **WHEN** the original turn failed and opened a follow-up window
- **AND** the follow-up reply also fails recoverably
- **THEN** the system returns its existing terminal failure behaviour — for a reply the system acted on, a spoken failure ("Sorry, I couldn't find that.", unless the handler voiced its own)
- **AND** does NOT open a third window
