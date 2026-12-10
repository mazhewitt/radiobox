## ADDED Requirements

### Requirement: A spoken shopping item is checked before it is sent

When `RADIOBOX_SHOPPING_ITEM_CHECK` is `on`, the system SHALL check the item of a SPOKEN shopping add (a `/listen` turn, on both the regex path and the language-model paths) before anything is sent. The item is checked after the normalisation every send applies, in this order: an item in the known-items list is `known`; a pronoun or filler alone ("that", "it", "me", "this", "them", "the", "some", "lots"), a single character, an item containing "shopping list" or "to the show", or an item that is only hesitations or bare non-answer words (the list in `continued-conversation`, "The shopping item question's reply is the item, not a command", step 2: "um", "uh", "you", "okay" and the rest) is `never`, so "add um to the shopping list" is asked about on a first attempt and not sent on a second; otherwise the Kev service is asked whether the item is a real thing a household would buy or a mishearing, and p(real item) at or above `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW` (default 0.5) is `kev_ok`, below it `kev_held`. A Kev error or timeout, or no Kev service configured (`RADIOBOX_RANKER_BACKEND` is not `kev`), is `kev_unavailable`. `known` and `never` ask no model. An item that is not sendable at all (empty, or a single character after normalisation) is not checked on a first attempt: today's validation reply ("I didn't catch what to add") answers it.

On a first attempt, `known`, `kev_ok` and `kev_unavailable` SHALL be sent exactly as today, with the spoken confirmation "added <item>". `never` and `kev_held` SHALL NOT be sent: the system SHALL speak "I heard '<item>'. What should I add?" and open a 10-second follow-up window for the answer (see `continued-conversation`). A shopping add is a first attempt unless it is the reply to that question, including an add that itself arrived through another window (a continuation join).

Typed adds (the WhatsApp control group), `/say` adds and direct `/mcp/tools/add_to_shopping_list` calls SHALL NOT be checked: the text is exact and there is nobody to ask. With the setting `off` (the default) no add is checked, no model is asked and no window opens: behaviour is exactly as before this requirement.

The known-items list starts from a seed compiled into the orchestrator and grows in a state file on the box (`RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH`, default `/var/lib/radiobox/shopping/known-items.txt`): an item is added when it is sent after `kev_ok`, or sent on a second attempt. A missing or unwritable state file is the seed alone; nothing is ever removed in this version.

Each checked item SHALL be logged on its turn with `item_check` (`known` / `never` / `kev_ok` / `kev_held` / `kev_unavailable`), `item_p` when Kev answered, and `item_attempt` (1 or 2).

#### Scenario: With the check off a spoken add is sent as today

- **WHEN** `RADIOBOX_SHOPPING_ITEM_CHECK` is `off`
- **AND** the user says "add chenith to the shopping list"
- **THEN** one WhatsApp message `chenith` is sent and the orchestrator speaks "added chenith"
- **AND** Kev is not asked and no follow-up window opens

#### Scenario: A known item is sent without asking Kev

- **WHEN** the check is on and the user says "add butter to the shopping list"
- **AND** `butter` is in the known-items list
- **THEN** one WhatsApp message `butter` is sent and the orchestrator speaks "added butter"
- **AND** Kev is not asked

#### Scenario: A never-item is asked about and nothing is sent

- **WHEN** the check is on and the recogniser hears "add that to the shopping list"
- **THEN** no WhatsApp message is sent and Kev is not asked
- **AND** the orchestrator speaks "I heard 'that'. What should I add?" and opens a follow-up window

#### Scenario: A Kev-held item is asked about and nothing is sent

- **WHEN** the check is on and the recogniser hears "add chenith to the shopping list"
- **AND** `chenith` is not a known item and Kev's p(real item) for it is below the hold threshold
- **THEN** no WhatsApp message is sent
- **AND** the orchestrator speaks "I heard 'chenith'. What should I add?" and opens a follow-up window
- **AND** the turn logs `item_check=kev_held` with `item_p` and `item_attempt=1`

#### Scenario: Kev unavailable sends the item as today

- **WHEN** the check is on and the item is neither known nor a never-item
- **AND** Kev errors, times out, or is not configured
- **THEN** the item is sent and spoken exactly as today, with `item_check=kev_unavailable`
- **AND** the item is not added to the known-items list

#### Scenario: A typed or direct-tool add is not checked

- **WHEN** the check is on and "add chenith to the shopping list" arrives as a WhatsApp control-group message, or `chenith` arrives on `POST /mcp/tools/add_to_shopping_list`
- **THEN** one WhatsApp message `chenith` is sent to the shopping-list group
- **AND** Kev is not asked and no question is asked

### Requirement: The answer to "What should I add?" is the item's second attempt

The reply to "I heard '<item>'. What should I add?" SHALL be taken as the item when `continued-conversation` reads it as one (a command, a courtesy phrase or a long capture is not the item) and checked again in the same order, with one difference: a second attempt never asks. A reply with no sendable item (a single character) is a `never` on the second attempt. `known`, `kev_ok`, `kev_held` and `kev_unavailable` SHALL be sent, with the spoken confirmation "added <item>", and the item SHALL be added to the known-items list (the speaker has now said it twice; a brand or foreign word the model does not know must still be addable). `never` SHALL NOT be sent: the orchestrator speaks "Sorry, I didn't catch that. Nothing was added." Stop or a dismissal ("never mind", "nothing") in the window SHALL send nothing. While the window is open the satellite listens without a wake word, so the speaker saying it again ("Hey Jarvis, add cheddar to the shopping list") arrives as this reply and is the second attempt.

#### Scenario: An item said a second time is sent

- **WHEN** the box asked "I heard 'chenith'. What should I add?"
- **AND** the reply is "chenith" and Kev holds it again
- **THEN** one WhatsApp message `chenith` is sent and the orchestrator speaks "added chenith"
- **AND** `chenith` is added to the known-items list and no further question is asked

#### Scenario: A never-item said twice is not sent and the box says so

- **WHEN** the box asked "I heard 'that'. What should I add?"
- **AND** the reply is "that"
- **THEN** no WhatsApp message is sent
- **AND** the orchestrator speaks "Sorry, I didn't catch that. Nothing was added."

### Requirement: An unanswered held item is sent with a question mark

When the question's window ends with no reply taken, a `kev_held` item SHALL be sent as a NEW WhatsApp message: the item exactly as a normal send would compose it, followed by a question mark ("chenith?"). Nothing is spoken when it is sent, and the item is not added to the known-items list. If the send fails, the failure SHALL be spoken as a failed add is, naming the item ("I couldn't add chenith. I couldn't reach WhatsApp, please try again."): delivery failure is never silent. This is a new message, not a change to an earlier one: the rule that the system never modifies a posted message is unaffected. A `never` item SHALL NOT be sent. The send is logged on the asking turn with `item_sent_unconfirmed=true`.

The held item is dropped without a send when the reply is taken, on a stop or dismissal in the window, and when a new spoken shopping add arrives first: the speaker has said it again. A spoken stop with the wake word ("Hey Jarvis, stop", or "stop everything") while the item is held drops it too, exactly as a bare "stop" inside the window does. Any other turn in between does not drop it — a courtesy reply or a command spoken into the window, or a newer wake that supersedes the question before its window opened: the question was asked and not answered. An orchestrator restart during the window loses the held item.

#### Scenario: Nobody answers: a Kev-held item is sent with a question mark

- **WHEN** the box asked "I heard 'chenith'. What should I add?" about a Kev-held item
- **AND** the window ends with no reply
- **THEN** exactly one WhatsApp message `chenith?` is sent
- **AND** nothing is spoken and `chenith` is not added to the known-items list

#### Scenario: Nobody answers: a never-item is not sent

- **WHEN** the box asked "I heard 'that'. What should I add?"
- **AND** the window ends with no reply
- **THEN** no WhatsApp message is sent

#### Scenario: Said again with the wake word cancels the held item

- **WHEN** the box asked about a Kev-held `chenith`
- **AND** before "chenith?" is sent the user wakes the box and says "add cheddar to the shopping list"
- **THEN** `cheddar` is sent and `chenith?` is never sent

#### Scenario: Said again with the wake phrase inside the window is the answer

- **WHEN** the box asked about a Kev-held "chenith"
- **AND** inside the window the speaker says "Hey Jarvis, add blorp to the shopping list" (heard without wake-word detection)
- **THEN** it is the second attempt: `blorp` is sent even though Kev holds it, and is added to the known-items list

#### Scenario: Stop with the wake word cancels the held item

- **WHEN** the box asked about a Kev-held "chenith"
- **AND** the user says "Hey Jarvis, stop" before "chenith?" is sent
- **THEN** nothing is sent, then or when the no-answer wait ends

#### Scenario: A failed question-mark send is spoken

- **WHEN** nobody answers the question about a Kev-held "chenith"
- **AND** the WhatsApp bridge is unreachable when "chenith?" is due
- **THEN** the orchestrator speaks "I couldn't add chenith. I couldn't reach WhatsApp, please try again."

## MODIFIED Requirements

### Requirement: User can add an item to the shopping list by voice

The system SHALL accept a voice utterance of the form "add &lt;item&gt; to the shopping list" (or close grammatical variants) and post a single WhatsApp message containing the item to a per-host configured group chat. Each utterance produces exactly one WhatsApp message — except a spoken add the shopping item check holds (see "A spoken shopping item is checked before it is sent"), which produces none, and whose item may later be sent once as a NEW message "<item>?" when nobody answers the question; the system SHALL NOT batch, deduplicate, or modify previously posted messages.

#### Scenario: Successful single-item add posts one WhatsApp message

- **WHEN** the user says "Hey Jarvis, add spaghetti to the shopping list"
- **AND** the WhatsApp bridge is reachable and authenticated
- **AND** `RADIOBOX_SHOPPING_LIST_GROUP_JID` is set to a valid group JID
- **THEN** exactly one WhatsApp message containing the text `spaghetti` is sent to the configured group within 5 seconds of the utterance ending
- **AND** the orchestrator speaks "added spaghetti" through Piper TTS
- **AND** the response envelope from `/listen` is `{ ok: true, tool: "add_to_shopping_list", result: { item: "spaghetti", group_jid: "...", wa_message_id: "...", tier: "wa_send", tts: <piper-diagnostic> }, error: null }`, where `tts` is present whenever confirmation speech was attempted

#### Scenario: Multiple sequential adds produce multiple messages

- **WHEN** the user says "add spaghetti to the shopping list" then 30 seconds later says "add olive oil to the shopping list"
- **THEN** two separate WhatsApp messages appear in the group, in chronological order, each containing exactly one item
- **AND** the orchestrator speaks confirmation for each independently
- **AND** the system does NOT attempt to combine, edit, or replace prior messages

#### Scenario: Item with conjunction is sent verbatim

- **WHEN** the user says "add spaghetti and tomatoes to the shopping list"
- **AND** the LLM extracts `item: "spaghetti and tomatoes"`
- **THEN** one WhatsApp message containing the text `spaghetti and tomatoes` is sent
- **AND** the system does NOT split the conjunction into two separate items or messages

#### Scenario: Item is normalized before sending

- **WHEN** the LLM extracts `item: "Could you Spaghetti  "` (mixed case, courtesy prefix, trailing whitespace)
- **THEN** the WhatsApp message body is `spaghetti` (lowercased, courtesy prefix stripped, whitespace trimmed)
- **AND** the spoken confirmation is "added spaghetti"
