## ADDED Requirements

### Requirement: A truncated command opens a boop-only continuation window

The system SHALL open a continuation window for a truncated command. When a wake turn's post-strip transcript ends in whisper's truncation marker (`...` or `…`), the remaining prefix contains a word, and no deterministic pre-claim takes the transcript, the system SHALL NOT route it. It SHALL hold the prefix as the conversation's outstanding `Continuation` (no candidates, no prompt) and open a follow-up window with `expecting_followup` and no `tts`; the satellite cues that window with its listening boop. The truncated capture SHALL be recorded as an activation like any other `/listen` request.

The next capture in the window SHALL be joined to the prefix (`prefix + " " + reply`) and routed as a normal command through the full router, deterministic pre-claims first. It SHALL NOT be resolved by the layered follow-up order (no decider call). If the joined command routes to no handler it receives the same no-route response a wake-initiated command would. A bare stop, dismissal or courtesy phrase SHALL be honoured exactly as in any follow-up window and the prefix dropped. Deadline expiry and a superseding wake SHALL drop the prefix silently. The joined turn counts as the conversation's one follow-up round: it SHALL NOT open a further window, including a second continuation. The joined turn's activation SHALL record the joined command as its transcript.

#### Scenario: A truncated shopping-list command is completed by the next capture

- **WHEN** the transcript is "jarvis, put eggs on the..." and the next capture is "shopping list"
- **THEN** the first turn returns `expecting_followup` with no `tts`
- **AND** the joined "put eggs on the shopping list" adds `eggs` to the shopping list without any LLM call

#### Scenario: A pre-claimed truncated command routes as today

- **WHEN** the transcript is "stop..."
- **THEN** it routes as stop and no continuation window opens

#### Scenario: A wake-phrase-only ellipsis is not a continuation

- **WHEN** the transcript is "hey jarvis..."
- **THEN** it takes the stripped-empty path and no continuation is held

#### Scenario: A dismissal drops the prefix

- **WHEN** a continuation is open and the reply is "never mind"
- **THEN** the window closes with the dismissal's brief ack and the prefix is dropped

#### Scenario: A new wake drops the prefix

- **WHEN** a continuation is open and a new wake supersedes it
- **THEN** the prefix is dropped and a later follow-up capture is not joined to it

## MODIFIED Requirements

### Requirement: A bounded no-wake follow-up window opens after a recoverable failure

After a turn that fails in a way the user can recover by re-speaking, the system MAY open a single bounded follow-up window: it SHALL speak a short clarifying prompt and then listen for the user's reply **without requiring the wake word**. The window SHALL be opened only when the originating skill explicitly requests one for that turn, or as a **continuation window** for a truncated command (see "A truncated command opens a boop-only continuation window"); absent either, behaviour is unchanged and the system returns to wake-listening exactly as it does today. A continuation window is opened by the system, not a skill, after no failure: it speaks NO prompt (its cue is the listening boop) and holds the truncated command's prefix rather than a question.

While the window is open, the orchestrator's `Conversation` is in the `AwaitingFollowUp` phase and holds the outstanding clarification (the question asked, the candidate answers, and the original failed query; for a continuation window, the held prefix, with no question and no candidates). The window is the same conversation as the originating turn (same `session_id`) and is bounded by a deadline; it closes on a resolved reply, on deadline expiry, or on a superseding wake. The window's own deadline — not the listen watchdog armed at `/listening/start` — bounds it: the watchdog defers to a live window (and to the still-resolving turn that opens it) and only backstops a window nothing else closed once its deadline plus a short grace has passed.

The first cut opens the window **only after a recoverable failure** (or for a truncated command's continuation), not after a successful turn. Opening after every successful turn is explicitly out of scope.

#### Scenario: A recoverable failure opens one no-wake window

- **WHEN** a turn fails recoverably and the originating skill requests a follow-up window
- **THEN** the system speaks the skill's clarifying prompt
- **AND** opens a VAD-endpointed capture that does not require the wake word
- **AND** the conversation is in `AwaitingFollowUp` with the clarification recorded as pending

#### Scenario: A successful turn does not open a follow-up window

- **WHEN** a turn resolves successfully and the skill did not request a follow-up window
- **THEN** no follow-up window opens
- **AND** the system returns to wake-listening as it does today

#### Scenario: A truncated command opens a continuation window without a skill request or a prompt

- **WHEN** a wake turn's transcript ends in whisper's truncation marker and no deterministic pre-claim takes it
- **THEN** a follow-up window opens with no skill request and no spoken prompt
- **AND** the conversation is in `AwaitingFollowUp` holding the truncated prefix

### Requirement: A follow-up reply is resolved by a layered order, not a single candidate match

A reply captured in a clarification follow-up window SHALL be resolved by the following order, short-circuiting at the first class that matches. A reply captured in a **continuation window** is NOT resolved by this order (see "A truncated command opens a boop-only continuation window"): a bare stop, dismissal or courtesy phrase is honoured as in classes 1 and the stop/courtesy rules, and anything else is joined to the held prefix and routed as an ordinary command. The class-4 discard and the higher certainty bar below do not apply to it — the user was cued by the boop and is finishing the command they began with the wake word.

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

#### Scenario: A continuation reply bypasses the layered order

- **WHEN** a continuation window is open holding the prefix "put eggs on the"
- **AND** the reply is "shopping list"
- **THEN** the system routes "put eggs on the shopping list" as an ordinary command, deterministic pre-claims first
- **AND** no follow-up classifier or decider is consulted
