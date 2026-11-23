# continued-conversation Specification

## Purpose
TBD - created by archiving change continued-conversation-no-rewake. Update Purpose after archive.

## Requirements

### Requirement: A bounded no-wake follow-up window opens after a recoverable failure

After a turn that fails in a way the user can recover by re-speaking, the system MAY open a single bounded follow-up window: it SHALL speak a short clarifying prompt and then listen for the user's reply **without requiring the wake word**. The window SHALL be opened only when the originating skill explicitly requests one for that turn; absent such a request, behaviour is unchanged and the system returns to wake-listening exactly as it does today.

While the window is open, the orchestrator's `Conversation` is in the `AwaitingFollowUp` phase and holds the outstanding clarification (the question asked, the candidate answers, and the original failed query). The window is the same conversation as the originating turn (same `session_id`) and is bounded by a deadline; it closes on a resolved reply, on deadline expiry, or on a superseding wake. The window's own deadline — not the listen watchdog armed at `/listening/start` — bounds it: the watchdog defers to a live window (and to the still-resolving turn that opens it) and only backstops a window nothing else closed once its deadline plus a short grace has passed.

The first cut opens the window **only after a recoverable failure**, not after a successful turn. Opening after every successful turn is explicitly out of scope.

#### Scenario: A recoverable failure opens one no-wake window

- **WHEN** a turn fails recoverably and the originating skill requests a follow-up window
- **THEN** the system speaks the skill's clarifying prompt
- **AND** opens a VAD-endpointed capture that does not require the wake word
- **AND** the conversation is in `AwaitingFollowUp` with the clarification recorded as pending

#### Scenario: A successful turn does not open a follow-up window

- **WHEN** a turn resolves successfully and the skill did not request a follow-up window
- **THEN** no follow-up window opens
- **AND** the system returns to wake-listening as it does today

### Requirement: A follow-up reply is resolved by a layered order, not a single candidate match

A reply captured in the follow-up window SHALL be resolved by the following order, short-circuiting at the first class that matches:

1. **Dismissal** — the reply is a rejection ("nothing", "not that", "never mind", and similar). The system SHALL close the window and run nothing.
2. **Confident complete command** — the reply independently parses as a complete, unambiguous command (a full tool call with all required arguments resolved), even if it does not answer the outstanding question. The system SHALL run it as a new turn that supersedes the outstanding clarification. This is required because a clarification prompt such as *"what would you like to play?"* is an open question whose answer space is any play intent, so a full command (e.g. "play Billie Eilish on Spotify", spoken without re-waking) is a legitimate answer and SHALL NOT be silently dropped. A classifier verdict of "unrelated" SHALL NOT be terminal: the reply SHALL still be offered to the class-2 routing guardrail, and only what that guardrail cannot route confidently SHALL be discarded.
3. **In-context fragment** — the reply is a bare answer the outstanding clarification disambiguates (e.g. "Radio 4" answering "which station?"). The system SHALL run the implied action.
4. **None of the above** — the reply does not match any class (cross-talk, unparseable, or low-confidence). The system SHALL silently DISCARD it (no dispatch to the general pipeline, no spoken response) and the window SHALL remain open until its deadline.

A reply resolved by class 2 or class 3 SHALL run as a new turn in the SAME conversation (same `session_id`) with a freshly bumped epoch. The false-trigger guard for the open no-wake microphone is that only a dismissal, a confident complete command, or a known in-context answer is acted on; everything else is discarded by class 4.

A class-2 command that cannot be routed to a definite action — the system cannot confidently determine which handler should take it, or the handler cannot produce a complete action from it — SHALL be DISCARDED rather than escalated to the general "unclear intent" fallback path that a wake-initiated turn would receive. An utterance captured in the no-wake window without a wake word SHALL clear a higher certainty bar than a wake-initiated one (which carried the user's explicit wake word as evidence they addressed the device); when that bar is not met, the system SHALL stay silent rather than guess.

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

- **WHEN** the follow-up window is open and a captured utterance looks command-like but cannot be confidently routed to a handler (or no handler produces a complete action)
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
- **THEN** the system returns its existing terminal failure behaviour
- **AND** does NOT open a third window

### Requirement: A clarification may declare what a dismissal does

A clarification that opens a follow-up window MAY declare a dismissal fallback: an action to run when the reply is a class-1 dismissal ("no", "nothing", "not that", and similar). When a fallback is declared, a dismissal SHALL close the window and run the fallback action in the same conversation with a bumped epoch, instead of running nothing. When no fallback is declared, a dismissal SHALL behave exactly as today: close the window, brief acknowledgement, run nothing. A stop command SHALL still resolve source-independently ahead of the dismissal check, and silence until the deadline SHALL still close the window silently regardless of any fallback.

#### Scenario: Dismissal runs the declared fallback

- **WHEN** the follow-up window was opened by a yes/no offer whose fallback is "play the latest episode"
- **AND** the user replies "no"
- **THEN** the window closes and the latest episode plays

#### Scenario: Windows without a fallback are unchanged

- **WHEN** the follow-up window was opened by a "which station?" clarification with no fallback
- **AND** the user replies "no"
- **THEN** the window closes with a brief acknowledgement and nothing runs

#### Scenario: Stop still wins over a fallback

- **WHEN** a window with a declared fallback is open and prior playback is ducked underneath
- **AND** the user says "stop"
- **THEN** playback stops, the window closes, and the fallback does not run

#### Scenario: Deadline expiry ignores the fallback

- **WHEN** a window with a declared fallback reaches its deadline with no reply
- **THEN** the window closes silently and the fallback does not run

### Requirement: A bare courtesy reply closes the follow-up window silently

A reply captured in the follow-up window that is a bare courtesy phrase (the `speech-understanding` closed courtesy set, e.g. "thank you", "thanks", "cheers") SHALL close the window and run nothing, WITHOUT the brief spoken acknowledgement a dismissal receives — the user is signing off, and an "Okay." would talk over them. It is checked after the stop and dismissal classes, so negated forms ("no thank you", "no thanks") keep their dismissal meaning. Playback ducked for the window SHALL be restored exactly as for a dismissal.

#### Scenario: Thank-you inside an open window closes it without an ack

- **WHEN** the follow-up window is open
- **AND** the user replies "thank you"
- **THEN** the window closes, nothing runs and nothing is spoken
- **AND** ducked playback is restored

#### Scenario: A negated courtesy reply is still a dismissal

- **WHEN** the follow-up window is open
- **AND** the user replies "no thank you"
- **THEN** the reply is handled as a dismissal (window closed, brief ack), not as a courtesy sign-off
