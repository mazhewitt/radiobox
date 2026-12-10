## ADDED Requirements

### Requirement: The shopping item question's reply is the item, not a command

A follow-up window opened by the shopping item check ("I heard '<item>'. What should I add?", see `shopping-list-write`) is read without the classifier, the follow-up decider, the skill picker or any language model. While it is open the microphone listens without a wake word, so the reply SHALL be read in this deterministic order, which is this window's false-trigger guard:

1. A bare stop or dismissal ("stop", "never mind", "nothing") SHALL close the window and drop the held item: nothing is sent, then or later. A bare courtesy phrase ("thank you") SHALL close the window but is neither an answer nor a cancel: the held item stays and follows the no-answer rule.
2. A reply with no word in it (silence or punctuation only), or a reply that is ONLY hesitations or bare non-answer words, alone or repeated ("um...", "um um", "uh, um", "you.", "okay"), is not an answer: nothing is sent or spoken, the held item stays held and the window keeps listening until its deadline. Matched case-insensitively with punctuation and dots removed, the hesitations are "um", "umm", "uh", "uhh", "er", "err", "erm", "hmm", "hm", "mm", and the non-answer words are "mmm", "ah", "oh", "eh", "you" (what the recogniser writes for silence), "yes", "yeah", "yep", "okay", "ok", "right", "so", "well", "bye". A word step 1 already reads ("no" is a dismissal) keeps that meaning.
3. A reply in the shopping-list add shape ("put cheddar on the shopping list", with or without the wake phrase) is the item as it stands.
4. Otherwise, a reply some handler's claim takes is a command ONLY when that claim is fully resolved without a model (it carries the resolved command or result, or its handler declares its dispatch model-free): it SHALL run as a new turn in the same conversation, and the held item is not taken (it follows the no-answer rule). A keyword-only claim (a bare "BBC" or "Spotify" anywhere in the capture, whose handler would go on to a model) is NOT a command in this window: the reply goes on to steps 5 and 6.
5. Otherwise, a reply of more than six words is not an answer: the window keeps listening until its deadline.
6. Otherwise the reply, with its leading hesitations (the hesitations of step 2, only from the front) and every trailing full stop and "…" removed, is framed as "add <reply> to the shopping list" and is the item ("um, plasters." is the item "plasters").

An item from step 3 or 6 SHALL be dispatched to the shopping-list handler as the item's second attempt, as a new turn in the same conversation. Because a reply captured at the very end of the window is still being transcribed when the window ends, the orchestrator SHALL keep taking this window's reply for a short grace (3 seconds) past the window it announced.

#### Scenario: A reply to the shopping item question bypasses the decider

- **WHEN** the box asked "I heard 'chenith'. What should I add?"
- **AND** the reply, without a wake word, is "cheddar."
- **THEN** "add cheddar to the shopping list" is dispatched to the shopping-list handler
- **AND** neither the follow-up decider nor the skill picker is consulted
- **AND** a reply of "put cheddar on the shopping list" is dispatched as it is

#### Scenario: A hesitation is not an answer

- **WHEN** the box asked about a Kev-held "plasters"
- **AND** the reply, without a wake word, is "um..." (or "you." or "um um.")
- **THEN** nothing is sent, nothing is spoken and no model is asked
- **AND** "plasters" stays held and the window keeps listening
- **AND** a later reply "plasters." in the same window is the item and is sent
- **AND** a reply "um, plasters." is the item "plasters"

#### Scenario: Stop and dismissal still close the shopping item question

- **WHEN** the box asked "I heard 'chenith'. What should I add?"
- **AND** the reply is "stop", "never mind" or "nothing"
- **THEN** the window closes and nothing is sent, then or when the window would have ended

#### Scenario: A courtesy reply closes the shopping item question without cancelling it

- **WHEN** the box asked about a Kev-held "chenith"
- **AND** the reply is "thank you"
- **THEN** the window closes
- **AND** when the no-answer wait ends, "chenith?" is sent

#### Scenario: A command spoken into the shopping item question runs as a command

- **WHEN** the box asked about a Kev-held "chenith"
- **AND** the reply, without a wake word, is "Hey Jarvis, play Radio 4"
- **THEN** the play command runs as a new turn and nothing is added to the shopping list
- **AND** when the no-answer wait ends, "chenith?" is sent

#### Scenario: A keyword-only claim in the shopping item question is not a command

- **WHEN** the box asked "I heard 'chenith'. What should I add?"
- **AND** the microphone picks up "and you can watch the whole series on BBC iPlayer now" from the television
- **THEN** no model is asked, nothing is played and nothing is sent
- **AND** the window keeps listening

#### Scenario: A long capture in the shopping item question is not an answer

- **WHEN** the box asked "I heard 'chenith'. What should I add?"
- **AND** the microphone picks up "and now the news at six o'clock with sarah" (nine words) from the television
- **THEN** nothing is sent and the window keeps listening

## MODIFIED Requirements

### Requirement: A bounded no-wake follow-up window opens after a recoverable failure

After a turn that fails in a way the user can recover by re-speaking, the system MAY open a single bounded follow-up window: it SHALL speak a short clarifying prompt and then listen for the user's reply **without requiring the wake word**. The window SHALL be opened only when the originating skill explicitly requests one for that turn, or as a **continuation window** for a truncated command (see "A truncated command opens a boop-only continuation window"); or by the shopping item check for a held item (see "The shopping item question's reply is the item, not a command"); absent all of these, behaviour is unchanged and the system returns to wake-listening exactly as it does today. A continuation window is opened by the system, not a skill, after no failure: it speaks NO prompt (its cue is the listening boop) and holds the truncated command's prefix rather than a question.

While the window is open, the orchestrator's `Conversation` is in the `AwaitingFollowUp` phase and holds the outstanding clarification (the question asked, the candidate answers, and the original failed query; for a continuation window, the held prefix, with no question and no candidates). The window is the same conversation as the originating turn (same `session_id`) and is bounded by a deadline; it closes on a resolved reply, on deadline expiry, or on a superseding wake. The window's own deadline — not the listen watchdog armed at `/listening/start` — bounds it: the watchdog defers to a live window (and to the still-resolving turn that opens it) and only backstops a window nothing else closed once its deadline plus a short grace has passed.

The first cut opens the window **only after a recoverable failure** (or for a truncated command's continuation, or when the shopping item check holds a heard item — nothing is sent, so the add has not succeeded), not after a successful turn. Opening after every successful turn is explicitly out of scope.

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

#### Scenario: A held shopping item opens the shopping item question

- **WHEN** the shopping item check holds a spoken item ("chenith")
- **THEN** the system speaks "I heard 'chenith'. What should I add?"
- **AND** the conversation is in `AwaitingFollowUp` with a shopping-item clarification pending

### Requirement: A follow-up reply is resolved by a layered order, not a single candidate match

A reply captured in a clarification follow-up window SHALL be resolved by the following order, short-circuiting at the first class that matches. A reply captured in a **continuation window** is NOT resolved by this order (see "A truncated command opens a boop-only continuation window"): a bare stop, dismissal or courtesy phrase is honoured as in classes 1 and the stop/courtesy rules, and anything else is joined to the held prefix and routed as an ordinary command. The class-4 discard and the higher certainty bar below do not apply to it — the user was cued by the boop and is finishing the command they began with the wake word. A reply captured in the **shopping item question** ("I heard '<item>'. What should I add?") is NOT resolved by this order either and never reaches the classifier, the decider or the picker: it is read by the deterministic order in "The shopping item question's reply is the item, not a command", which is that window's false-trigger guard.

1. **Dismissal** — the reply is a rejection ("nothing", "not that", "never mind", and similar). The system SHALL close the window and run nothing.
2. **Confident complete command** — the reply independently parses as a complete, unambiguous command (a full tool call with all required arguments resolved), even if it does not answer the outstanding question. The system SHALL run it as a new turn that supersedes the outstanding clarification. This is required because a clarification prompt such as *"what would you like to play?"* is an open question whose answer space is any play intent, so a full command (e.g. "play Billie Eilish on Spotify", spoken without re-waking) is a legitimate answer and SHALL NOT be silently dropped. A classifier verdict of "unrelated" SHALL NOT be terminal: the reply SHALL still be offered to the class-2 routing guardrail, and only what that guardrail cannot route confidently SHALL be discarded.
3. **In-context fragment** — the reply is a bare answer the outstanding clarification disambiguates (e.g. "Radio 4" answering "which station?"). The system SHALL run the implied action. On an **open** prompt (e.g. *"what would you like to play?"*), a reply that is not a stop, dismissal or courtesy, and that the routing guardrail places with the skill that asked but which that skill cannot use as a bare command, IS the answer: the system SHALL re-enter the asking skill with the reply framed as that skill's request (for BBC, as if the user had said "play <reply>"). Re-entry happens only when the asking skill could not use the bare reply at all; a reply that skill already acted on and that then failed (e.g. not found) SHALL NOT be re-entered — it is voiced once under the acted-on failure rule below, never retried. A reply the guardrail confidently places with a DIFFERENT skill (e.g. "what's the weather") is a class-2 command for that skill, not an answer. A **closed** prompt gets no such re-entry: only its offered candidates and the fragments they disambiguate are answers.
4. **None of the above** — the reply does not match any class (cross-talk, unparseable, or low-confidence). The system SHALL silently DISCARD it (no dispatch to the general pipeline, no spoken response) and the window SHALL remain open until its deadline.

A reply resolved by class 2 or class 3 SHALL run as a new turn in the SAME conversation (same `session_id`) with a freshly bumped epoch. The false-trigger guard for the open no-wake microphone is that only a dismissal, a confident complete command, or a known in-context answer is acted on; everything else is discarded by class 4. (The shopping item question has its own guard; see above.)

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

#### Scenario: A reply to the shopping item question bypasses the layered order

- **WHEN** the shopping item question is open for "chenith"
- **AND** the reply, without a wake word, is "cheddar."
- **THEN** "add cheddar to the shopping list" goes to the shopping-list handler as the item's second attempt
- **AND** no follow-up classifier, decider or picker is consulted

### Requirement: A continued conversation is capped at one follow-up round

A conversation SHALL carry at most ONE context-carried follow-up turn beyond the original. A turn that arrived via the follow-up window SHALL NOT itself open a further follow-up window, even if its outcome would otherwise offer one. This one-hop cap SHALL be enforced both where the window is offered (the round count is already exhausted) and where the reply is dispatched (a follow-up-sourced turn never re-arms the window). General multi-turn dialogue and topic-spanning follow-ups are out of scope. One exception: the shopping item question ("I heard '<item>'. What should I add?") MAY be opened by a turn that itself arrived via a follow-up window, including a continuation join, because that shopping add is still a first attempt; the chain stays bounded because the reply to the shopping item question never opens another window.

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

#### Scenario: The shopping item question may follow a follow-up turn

- **WHEN** a truncated "put chenith on the..." is completed in its continuation window
- **AND** the joined shopping add is held by the item check
- **THEN** the box asks "I heard 'chenith'. What should I add?" and opens the window, despite the one-hop cap
- **AND** the reply to that question opens no further window
