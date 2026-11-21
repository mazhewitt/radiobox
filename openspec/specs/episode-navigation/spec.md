# episode-navigation Specification

## Purpose
Heard-aware play of BBC on-demand programmes: the system remembers which episodes have been heard and where each was left, always selects the latest episode on a plain "play X", silently resumes a part-heard selection and says so, and offers the newest unheard episode when the latest has already been heard — never asking "continue where you left off?".
## Requirements
### Requirement: The resolver remembers per-episode position and heard state

The resolver SHALL persist, per BBC episode pid, the programme id, the last playback position, the furthest playback position, the duration, and the time last played. The record SHALL be updated from the resolver's own playback observation and written durably on end-of-file, pause, stop, and when the next item starts playing, whichever comes first. A write failure SHALL be logged and SHALL NOT affect playback. The memory SHALL survive resolver restarts and container redeploys. This memory is the only record of "where was I" in the system; the orchestrator SHALL NOT keep its own on-demand position cursor.

Two facts SHALL be derived from a record: `heard` is true when playback reached end-of-file or the furthest position is at least 90 % of the duration; `resume_from_s` is the last position when it is at least 120 seconds, and absent otherwise.

#### Scenario: Finishing an episode marks it heard

- **WHEN** an on-demand episode plays to end-of-file
- **THEN** its record shows `heard: true` and a furthest position equal to its duration
- **AND** the record is present after the resolver restarts

#### Scenario: Stopping late marks it heard without end-of-file

- **WHEN** the user stops an episode after its furthest position has passed 90 % of the duration
- **THEN** its record shows `heard: true`

#### Scenario: Stopping part-way records a resume position

- **WHEN** the user stops a 28-minute episode 14 minutes in
- **THEN** its record shows `heard: false` and `resume_from_s: 840`

#### Scenario: A brief listen does not create a resume point

- **WHEN** the user stops an episode 90 seconds in
- **THEN** its record shows `heard: false` and no `resume_from_s`

#### Scenario: Rewinding moves the resume point but not the heard judgement

- **WHEN** the user has reached 20 minutes into an episode, seeks back to 5 minutes, and stops
- **THEN** `resume_from_s` is 300 and the furthest position remains 1200

### Requirement: The resolver lists a programme's episodes with heard flags

The resolver SHALL expose `GET /programmes/:programme_id/episodes` for programmes in the RSS catalog, returning the programme's episodes newest-first, at most 50 by default, each carrying `episode_pid`, `title`, `subtitle`, `description` (the feed item's description text with markup stripped, `null` when the feed has none), `published_at`, `duration_s`, `heard`, `resume_from_s` (`null` when there is none), and `last_played_at` (the time the resolver last started or resumed that episode, `null` when it has never played). The entry with the greatest `last_played_at` is the programme's **cursor** for relative stepping; it survives end-of-file, stop and resolver restarts because it is read from the persisted memory, not from the live player state. The optional query parameter `edition_of=<episode_pid>` SHALL restrict the list to episodes of the same edition as that anchor, where "same edition" means the same pid prefix and a duration within a band around the anchor's duration. The optional query parameter `limit=<n>` (1 to 2000) SHALL replace the default cap of 50 so a topic search can span the whole feed; a value outside that range is HTTP 400 `validation`. A programme id with no RSS feed SHALL return HTTP 404 with `error.kind: "unknown_entity"`; feed failures SHALL use the existing `upstream_bad` mapping. The listing does not require the VPN.

#### Scenario: Listing a programme returns newest-first with flags

- **WHEN** the orchestrator requests `GET /programmes/b006qshd/episodes` after the newest episode was heard yesterday
- **THEN** the response is HTTP 200 with `episodes[0].heard: true` and every other entry's `heard` reflecting the memory
- **AND** entries are ordered by `published_at` descending and number at most 50
- **AND** the episode heard yesterday carries a non-null `last_played_at`; entries never played carry `last_played_at: null`
- **AND** each entry carries `description` (the feed's description text, or `null`)

#### Scenario: Edition filter keeps the list to the anchor's edition

- **WHEN** the More or Less feed interleaves 28-minute Radio 4 episodes (`m0…` pids), 9-minute World Service episodes (`w3ct…` pids) and 6-minute bonus items (`p0…` pids)
- **AND** the orchestrator requests the listing with `edition_of=<a Radio 4 episode pid>`
- **THEN** every returned episode has an `m0…` pid and a duration in the Radio 4 band
- **AND** no World Service or bonus items are returned

#### Scenario: A limit raises the cap for a whole-feed search

- **WHEN** the More or Less feed holds more than 50 items (1,140 via the VM's UK exit on 2026-09-13) and the orchestrator requests the listing with `limit=2000`
- **THEN** the response carries every entry, newest-first
- **AND** `limit=0` or `limit=5000` is HTTP 400 with `error.kind: "validation"`

#### Scenario: Unknown programme

- **WHEN** the orchestrator requests the listing for an id that is not in the RSS catalog
- **THEN** the response is HTTP 404 with `error.kind: "unknown_entity"`
- **AND** no Tier 3 fallback is attempted

### Requirement: A plain play request always selects the latest episode and never asks about resuming

When the user asks to play an on-demand programme by name and the resolution is a Tier 1 (RSS) programme, the orchestrator SHALL consult the programme's episode listing before playing and SHALL always select the newest episode of the programme's edition. The system SHALL NOT ask whether to continue an older part-heard episode when a newer episode exists. If the listing cannot be obtained, the orchestrator SHALL play the newest episode exactly as it would without this capability.

#### Scenario: Newest episode unheard plays from the start

- **WHEN** the user says "play more or less" and the newest episode has no memory record
- **THEN** the newest episode plays from the start
- **AND** the confirmation is "Playing More or Less" with no position suffix
- **AND** no question is asked

#### Scenario: Newest episode part-heard resumes and says so

- **WHEN** the user says "play more or less" and the newest episode has `resume_from_s: 840`
- **THEN** the newest episode plays and is seeked to 840 seconds
- **AND** the confirmation is "Playing More or Less, <episode title>, from 14 minutes in"
- **AND** no question is asked

#### Scenario: A failed seek is not claimed as a resume

- **WHEN** the newest episode has a resume point but the seek after playback starts fails
- **THEN** the episode keeps playing from the start
- **AND** the confirmation is "Playing More or Less" with no "from N minutes in" suffix
- **AND** the failure is logged

#### Scenario: A newer episode wins over an older part-heard one

- **WHEN** the newest episode is unheard and the one before it has `resume_from_s: 600`
- **AND** the user says "play more or less"
- **THEN** the newest episode plays from the start
- **AND** the older episode is not mentioned and no question is asked

#### Scenario: Resume position under the floor plays from the start

- **WHEN** the newest episode's last position is 90 seconds
- **THEN** it plays from the start with no position suffix

#### Scenario: Listing unavailable falls open to today's behaviour

- **WHEN** the episode listing request fails, or times out twice
- **THEN** the newest episode plays from the start as before this capability
- **AND** the failure is logged

#### Scenario: A listing that times out once is retried, not abandoned

- **WHEN** the first episode listing request exceeds its budget (a cold feed parse on the Pi)
- **THEN** the orchestrator issues the request once more, joining the resolver's still-running parse
- **AND** a reply within the second budget is used as if the first had succeeded
- **AND** a refused connection is not retried

### Requirement: When the latest episode has been heard, the system offers the newest unheard one

When the newest episode of the edition is `heard`, the orchestrator SHALL NOT play it immediately. It SHALL speak "You've already listened to the latest episode. Would you like me to find one you haven't listened to?" and open a follow-up window whose single candidate is the newest unheard episode of the same edition within the listing. A reply that accepts the candidate SHALL play that episode and name it in the confirmation, resuming from its own `resume_from_s` (with the "from N minutes in" suffix) when it has one. A dismissal ("no" and equivalents) SHALL play the latest episode anyway. Silence until the window's deadline SHALL play nothing. When no unheard episode of the edition exists within the listing, the orchestrator SHALL NOT ask; it SHALL speak "You've heard everything recent, playing the latest." and play the newest episode.

#### Scenario: Yes plays the newest unheard episode and names it

- **WHEN** the newest episode is heard and the second-newest same-edition episode "Is every card shuffle unique?" is unheard
- **AND** the user says "play more or less" and replies "yes" to the question
- **THEN** that episode plays from the start
- **AND** the confirmation is "Playing More or Less, Is every card shuffle unique?"

#### Scenario: Yes to a part-heard candidate resumes it

- **WHEN** the offered unheard candidate has `resume_from_s: 300`
- **AND** the user replies "yes"
- **THEN** it plays seeked to 300 seconds and the confirmation ends "from 5 minutes in"

#### Scenario: The offer skips heard items and other editions

- **WHEN** the two newest Radio 4 episodes are heard, a World Service episode sits between them and the third Radio 4 episode is unheard
- **THEN** the offered candidate is the third Radio 4 episode

#### Scenario: No plays the latest anyway

- **WHEN** the question has been asked and the user replies "no"
- **THEN** the newest episode plays
- **AND** the confirmation is "Playing More or Less" (with a resume suffix only if that episode has a resume position)

#### Scenario: Silence plays nothing

- **WHEN** the question has been asked and the window reaches its deadline with no reply
- **THEN** nothing plays and the window closes silently

#### Scenario: Everything recent heard

- **WHEN** every same-edition episode in the listing is heard
- **THEN** the orchestrator speaks "You've heard everything recent, playing the latest." and plays the newest episode
- **AND** no follow-up window is opened

#### Scenario: A channel that cannot ask plays the latest and says so

- **WHEN** the newest episode is heard and an unheard one exists
- **AND** the request arrives on a channel that cannot open a follow-up window (the MCP `play_audio` tool, the `/say` text path, or a turn that has already used its follow-up round)
- **THEN** the orchestrator does not ask and does not refuse; it plays the newest episode (resuming if it has a resume point)
- **AND** speaks "You've already listened to the latest episode, playing it anyway." so the replay is never silent

#### Scenario: Offer cannot be built

- **WHEN** the newest episode is heard but the edition-filtered listing needed to pick the offer fails or times out
- **THEN** the orchestrator plays the newest episode and speaks "You've already listened to the latest episode, playing it anyway."
- **AND** it never replays a known-heard episode silently

### Requirement: Playing a specific episode by pid

The resolver SHALL accept an optional `episode_pid` on `POST /play/chosen`; when present and the candidate resolves via Tier 1, the resolver SHALL play the feed item with that pid instead of the newest. An `episode_pid` not present in the feed SHALL return HTTP 404 with `error.kind: "unknown_entity"`. Play responses and `GET /state` SHALL carry `programme_id` and `episode_pid` for on-demand items so the orchestrator can identify what is playing.

#### Scenario: Play by pid selects that item

- **WHEN** the orchestrator posts a More or Less candidate with `episode_pid` of the third feed item
- **THEN** the third item's enclosure plays
- **AND** the response and `GET /state` report that `episode_pid`

#### Scenario: Unknown pid is a typed miss

- **WHEN** the orchestrator posts an `episode_pid` that is not in the programme's feed
- **THEN** the response is HTTP 404 with `error.kind: "unknown_entity"` and nothing plays

### Requirement: Tier 3 programmes are unaffected

Programmes that resolve via Tier 3 (no RSS feed) SHALL play exactly as before: newest item, no listing, no question. The resolver MAY record their episode memory when it knows the episode pid.

#### Scenario: Tier 3 brand plays without a question

- **WHEN** the user asks for a programme that resolves only via the Tier 3 brand path
- **THEN** it plays as before and no heard-aware question is asked

### Requirement: An episode selector on a play request picks a specific episode of a programme

When a play request for an on-demand programme carries an `episode` selector and the programme resolves via Tier 1 (RSS), the orchestrator SHALL classify the selector deterministically (no LLM in the selection path) as one of: a relative ordinal (`previous`, `before`, `older`, `earlier` = the older neighbour; `next`, `after`, `newer` = the newer neighbour), the newest (`latest`, `newest`), a relative date (`yesterday`, a weekday name, `last <weekday>`, `last week`), a **resume phrase** (after lowercasing, stripping punctuation, collapsing whitespace and removing one optional leading `from`/`at`/`back`, the token equals one of `where i left off`, `where we left off`, `where you left off`, `where i left it`, `where we left it`, `where i stopped`, `where we stopped`, `where i was`, `where we were`, `where i paused it`, `where i paused`, `continue`, `carry on`, `resume`; whole-token equality only, checked before the date and topic classes), or otherwise a **topic phrase** (see "A topic phrase picks the best-matching episode"). It SHALL then obtain the programme's episode listing, resolve the selector against it, and play the selected episode by its pid. A bare number or a word ordinal (`3`, `second`) is NOT a selector on BBC programmes: the feeds carry no episode numbers and the request SHALL behave as if no selector were given (the plain heard-aware play of the newest episode). A selector token that is empty after trimming SHALL also behave as if no selector were given. A resume phrase SHALL play the programme's cursor episode by its pid from that episode's own `resume_from_s` (subject to the resume floor), named as a stepped-to episode is. A cursor older than the default listing (the newest 50) SHALL be looked up in the whole feed before giving up, so a years-old episode reached by a topic phrase still resumes; when the programme has no cursor, the cursor is in no listing of the feed, or the pick resolves only via Tier 3, a resume phrase SHALL behave as if no selector were given.

A selector that resolves no episode — no cursor for a relative ordinal (a resume phrase without a cursor is not a miss, see above), a step off the older end of the listing, no episode on or before the target date, no episode matching a topic phrase — SHALL speak "I couldn't find that episode." and SHALL NOT play; it SHALL NOT fall back to the newest episode. A recognised selector other than a resume phrase on a programme that resolves only via Tier 3 SHALL likewise speak "I couldn't find that episode." and play nothing. When the listing cannot be obtained (transport failure, timeout, 404), the request SHALL play the newest episode exactly as a request without a selector does, and log the failure. Selector behaviour SHALL be identical on the scoped BBC path, the aggregator (ASR-degraded) path and the MCP `play_audio` tool, except that a surface that cannot ask returns the miss as `unknown_entity` instead of a spoken question where a question is specified below.

#### Scenario: "previous" plays the older neighbour of the cursor

- **WHEN** the More or Less listing is `[E5, E4, E3, …]` (newest-first, one edition) and the cursor is `E4`
- **AND** the user says "play the previous More or Less"
- **THEN** `E3` plays by its `episode_pid`
- **AND** the confirmation is "Playing More or Less, <title of E3>"

#### Scenario: "next" plays the newer neighbour of the cursor

- **WHEN** the cursor is `E3` in the listing `[E5, E4, E3, …]`
- **AND** the user says "play the next More or Less"
- **THEN** `E4` plays and is named in the confirmation

#### Scenario: Stepping does not skip heard episodes

- **WHEN** the cursor is `E5` and `E4` is `heard`
- **AND** the user says "play the one before More or Less"
- **THEN** `E4` plays (resuming from its own `resume_from_s` when it has one)
- **AND** no unheard-episode question is asked

#### Scenario: "latest" plays the newest episode through the heard-aware path

- **WHEN** the user says "play the latest More or Less"
- **THEN** the request behaves exactly as "play More or Less": newest unheard plays, newest part-heard resumes and says so, newest heard asks

#### Scenario: A number is not a selector on BBC

- **WHEN** the user says "play episode 3 of More or Less" (or "the second More or Less")
- **THEN** the request behaves exactly as "play More or Less"
- **AND** nothing is spoken about the number

#### Scenario: An unrecognised token is a topic phrase, not a plain play

- **WHEN** the user says "play the More or Less about card shuffles" and the scoped extraction yields `episode = "about card shuffles"`
- **THEN** the token is treated as a topic phrase and scored against the listing (see "A topic phrase picks the best-matching episode")
- **AND** the request does NOT silently play the newest episode

#### Scenario: No cursor for a relative ordinal is a spoken miss

- **WHEN** no episode of More or Less has ever played on this resolver (every listing entry has `last_played_at: null`) and nothing of it is playing
- **AND** the user says "play the previous More or Less"
- **THEN** the orchestrator speaks "I couldn't find that episode." and nothing plays

#### Scenario: Stepping off the older end is a spoken miss

- **WHEN** the cursor is the oldest episode in the listing
- **AND** the user says "play the previous More or Less"
- **THEN** the orchestrator speaks "I couldn't find that episode." and nothing plays

#### Scenario: A selector on a Tier 3 programme is a spoken miss

- **WHEN** the user names a programme that resolves only via the Tier 3 brand path and adds "the previous"
- **THEN** the orchestrator speaks "I couldn't find that episode." and nothing plays
- **AND** the same programme without a selector plays as before

#### Scenario: Listing unavailable with a selector falls open to the newest

- **WHEN** the user says "play the previous More or Less" and the episode listing request fails or times out
- **THEN** the newest episode plays as a plain "play More or Less" would
- **AND** the failure is logged

#### Scenario: A miss on a surface that cannot ask is a typed error

- **WHEN** an MCP client posts `play_audio` with `episode: "previous"` and the selector resolves nothing
- **THEN** the response is HTTP 404 `unknown_entity` and nothing plays

#### Scenario: A resume phrase with a cursor resumes the cursor episode

- **WHEN** the More or Less cursor is `E4`, whose `resume_from_s` is 840
- **AND** the user says "play More or Less from where I left off" and the extraction yields `episode = "where I left off"`
- **THEN** `E4` plays by its `episode_pid` and seeks to 840 s
- **AND** the confirmation is "Playing More or Less, <title of E4>, from 14 minutes in"

#### Scenario: A resume phrase finds a cursor older than the default listing

- **WHEN** the More or Less cursor is a years-old episode `E1` (reached by a topic phrase, then paused) that is not among the newest 50 entries
- **AND** the user says "play More or Less where I left off"
- **THEN** `E1` is found in the whole-feed listing and plays by its `episode_pid` from its own `resume_from_s`
- **AND** the newest episode does NOT play

#### Scenario: A resume phrase with no cursor plays as no selector

- **WHEN** More or Less has never been played (no cursor)
- **AND** the user says "play More or Less where I left off"
- **THEN** the request behaves exactly as "play More or Less": the plain heard-aware play of the newest episode
- **AND** it does NOT speak "I couldn't find that episode."

#### Scenario: A phrase merely containing a resume phrase is still a topic

- **WHEN** the extraction yields `episode = "the one about where I was born"`
- **THEN** the token is a topic phrase, not a resume phrase, and is scored against the listing

#### Scenario: Spotify is unaffected by resume phrases

- **WHEN** the user asks for a Spotify show with `episode = "where I left off"`
- **THEN** the token stays unclassifiable under "Spotify episode selector by position and relative date" and the default latest episode plays, exactly as before this change

### Requirement: Relative stepping anchors on the programme's cursor and stays within its edition

For a relative ordinal the orchestrator SHALL anchor on the programme's cursor: the episode the resolver reports as currently playing when it belongs to the named programme, otherwise the listing entry with the greatest `last_played_at`. The step SHALL be taken within the cursor's edition (the listing filtered with `edition_of=<cursor pid>`), so "the one before" the Radio 4 edition is the previous Radio 4 edition, never the World Service cut or a bonus item published in between.

#### Scenario: The cursor survives finishing the episode

- **WHEN** the newest More or Less played to end-of-file an hour ago and nothing is playing now
- **AND** the user says "play the one before More or Less"
- **THEN** the second-newest same-edition episode plays

#### Scenario: The cursor survives a resolver restart

- **WHEN** the resolver has been restarted since More or Less last played
- **AND** the user says "play the previous More or Less"
- **THEN** the step is taken from the episode that last played, read from the persisted memory

#### Scenario: Stepping skips other editions

- **WHEN** the feed interleaves a 28-minute Radio 4 episode (`m0…`), then a 9-minute World Service episode (`w3ct…`), then the previous Radio 4 episode
- **AND** the cursor is the newest Radio 4 episode and the user says "play the previous More or Less"
- **THEN** the previous Radio 4 episode plays, not the World Service one

#### Scenario: A live-playing episode is the cursor even when an older one played later

- **WHEN** More or Less `E3` is currently playing on the resolver
- **AND** the user says "play the next More or Less"
- **THEN** `E4` plays, anchored on `E3`, regardless of which episode has the greatest `last_played_at`

### Requirement: Relative dates pick the nearest episode on or before the target

For a relative-date selector the orchestrator SHALL resolve the token to a calendar date (`yesterday`; a weekday name or `last <weekday>` = the most recent past occurrence; `last week` = seven days back) and select the episode whose `published_at` is nearest on or before that date. The search SHALL be restricted to the cursor's edition when the programme has a cursor, and to the newest listing entry's edition otherwise. When no episode falls on or before the target date within the listing, the orchestrator SHALL speak "I couldn't find that episode." and play nothing.

#### Scenario: "last Saturday's" picks the episode published on or before that Saturday

- **WHEN** today is Wednesday 2026-09-16 and More or Less has Radio 4 episodes published 2026-09-12 (Saturday) and 2026-09-05
- **AND** the user says "play last Saturday's More or Less"
- **THEN** the 2026-09-12 episode plays and is named

#### Scenario: "yesterday" with no episode that day picks the one before

- **WHEN** today is 2026-09-16 and the nearest episode on or before 2026-09-15 was published 2026-09-12
- **AND** the user says "play More or Less from yesterday"
- **THEN** the 2026-09-12 episode plays

#### Scenario: A date older than the listing is a spoken miss

- **WHEN** the listing's oldest entry is newer than the target date
- **THEN** the orchestrator speaks "I couldn't find that episode." and nothing plays

### Requirement: "Next" on the newest episode asks about the one before

When a `next` / `after` / `newer` selector is applied while the cursor is already the newest episode of its edition, the orchestrator SHALL NOT refuse and SHALL NOT replay the newest. On a channel that can ask it SHALL speak "That's the newest one. The one before is <title>, shall I play it?" and open a follow-up window whose single candidate is the episode before the cursor. An accepting reply SHALL play that episode (resuming from its `resume_from_s` when it has one) and name it; a dismissal or silence SHALL play nothing. On a channel that cannot ask, the request is a miss ("I couldn't find that episode." or `unknown_entity`). When the cursor is the only episode of its edition in the listing, the request is a spoken miss.

#### Scenario: Yes plays the one before

- **WHEN** the cursor is the newest episode and the user says "play the next More or Less", then replies "yes"
- **THEN** the episode before the cursor plays
- **AND** the confirmation is "Playing More or Less, <its title>"

#### Scenario: No plays nothing

- **WHEN** the question has been asked and the user replies "no"
- **THEN** nothing plays and the window closes

#### Scenario: Next on the newest via a channel that cannot ask

- **WHEN** the `/say` text path (or an MCP client) sends "play the next More or Less" with the cursor on the newest episode
- **THEN** no question is asked, nothing plays, and the miss is returned

### Requirement: Bare stepping phrases apply to the programme that is playing or was last played

When the user says a stepping phrase without naming a programme — "play the one before", "the previous one", "play the next one", "an older one", "the one after" — and the BBC provider is current with an on-demand item, the system SHALL treat it as a relative ordinal on that item's programme, anchored on its cursor, with the same behaviour as if the programme had been named. The phrase SHALL be recognised deterministically without a language-model call. When the BBC provider is not current, or the current BBC item is live radio, the phrase SHALL NOT be claimed by this capability. The bare playback verbs `next` and `previous` are unchanged: on the BBC provider they keep the "there's nothing to skip on the radio" refusal.

#### Scenario: "play the one before" steps the playing programme

- **WHEN** More or Less `E5` is playing and the user says "play the one before"
- **THEN** `E4` plays and the confirmation is "Playing More or Less, <title of E4>"

#### Scenario: "the previous one" after the episode has finished

- **WHEN** More or Less finished playing ten minutes ago, nothing else has played, and the user says "play the previous one"
- **THEN** the episode before the one that finished plays

#### Scenario: The bare phrase is not claimed while Spotify is current

- **WHEN** a Spotify show is playing and the user says "play the previous one"
- **THEN** this capability does not claim the utterance and routing proceeds as before this change

#### Scenario: Bare next and previous verbs are still refused

- **WHEN** More or Less is playing and the user says "next"
- **THEN** the system speaks "there's nothing to skip on the radio" and playback is unaffected

### Requirement: A stepped-to episode is named and resumes

Whenever an episode is selected by a selector or by a bare stepping phrase, the confirmation SHALL be "Playing <programme>, <episode title>", with ", from N minutes in" appended when that episode has a `resume_from_s` at or above the resume floor and the seek succeeded. The play SHALL be recorded as the programme's cursor for the next step, and as the BBC provider's last on-demand item for provider-named resume.

#### Scenario: Stepping back to a half-heard episode resumes it

- **WHEN** the episode before the cursor has `resume_from_s: 840`
- **AND** the user says "play the previous More or Less"
- **THEN** it plays seeked to 840 seconds and the confirmation ends "from 14 minutes in"

#### Scenario: A failed seek on a stepped-to episode is not claimed

- **WHEN** the stepped-to episode has a resume point but the seek fails
- **THEN** it keeps playing from the start and the confirmation has no "from N minutes in" suffix

#### Scenario: Two steps in a row walk the listing

- **WHEN** the user says "play the previous More or Less" and then, once it is playing, "play the one before"
- **THEN** the second step is taken from the episode the first step played, two positions below the original cursor

### Requirement: A topic phrase picks the best-matching episode

When the `episode` selector on a Tier 1 programme is a topic phrase ("about card shuffles", "with the seagulls", "card shuffles"), the orchestrator SHALL request the programme's whole feed (the listing with the raised `limit`), restricted to the edition of the programme's cursor when it has one, and SHALL score the phrase against each entry's `title`, `subtitle` and `description` with a deterministic token scorer — no LLM in the selection path. Leading filler ("about", "on", "with", "the one about", "the one with") SHALL be stripped from the phrase before scoring. Scores SHALL be ranked highest first; at equal score an unheard entry SHALL rank above a heard one, and a newer entry above an older one.

The decision SHALL be: **confident** when the top score is at or above the confidence threshold and either no runner-up exists or the runner-up is below the ambiguity margin beneath it — play the top entry by pid and name it ("Playing More or Less, Is every card shuffle unique?"), resuming from its saved position when it has one; **ambiguous** when the top score is at or above the threshold but one or more runners-up are within the margin — speak "I found a few. <title 1>, <title 2>, or <title 3>. Which one?" naming at most three, and open a follow-up window whose candidates are those entries, so the reply resolves by the existing layered order (a spoken title, "the first one", "the second", or a dismissal); **miss** when the top score is below the threshold — speak "I couldn't find that episode." and play nothing. Thresholds are fixed constants of the orchestrator, not tunables. A surface that cannot ask SHALL return the ambiguous case as `unknown_entity` whose message lists the candidate titles. Each SPOKEN title SHALL be bounded so the question fits the TTS budget — a `<head>:` prefix shared by every named title is dropped, a question title is cut after its `?`, then at most eight words are spoken — while the follow-up candidate labels keep the complete title.

#### Scenario: A confident topic match auto-plays and is named

- **WHEN** the More or Less feed contains exactly one entry whose title or description mentions card shuffles
- **AND** the user says "play the More or Less about card shuffles"
- **THEN** that entry plays by its `episode_pid`
- **AND** the confirmation is "Playing More or Less, <its title>"
- **AND** no question is asked

#### Scenario: A topic match resumes a part-heard episode

- **WHEN** the confidently matched entry carries `resume_from_s: 840`
- **THEN** it resumes from 14 minutes in and the confirmation ends ", from 14 minutes in"

#### Scenario: Unheard outranks heard at equal score

- **WHEN** two entries score equally for "sick leave" and one is `heard: true`
- **AND** the scores are within the ambiguity margin of each other
- **THEN** the unheard entry is named first in the question

#### Scenario: An ambiguous topic asks with up to three titles

- **WHEN** three entries score within the ambiguity margin of the top score for "the seagulls"
- **THEN** the orchestrator speaks "I found a few. <title A>, <title B>, or <title C>. Which one?"
- **AND** a follow-up window opens with exactly those three candidates
- **AND** replying "the second one" plays `<title B>` by pid and names it
- **AND** replying "no" closes the window and plays nothing

#### Scenario: A topic search spans the whole feed

- **WHEN** the only entry matching "Brexit ten years" is the 300th newest item
- **THEN** it is found and plays

#### Scenario: A topic search stays in the cursor's edition

- **WHEN** the programme's cursor is a Radio 4 (`m0…`) episode
- **AND** a World Service (`w3ct…`) entry would score highest for the phrase
- **THEN** the World Service entry is not considered and the best Radio 4 entry decides the outcome

#### Scenario: No topic match is a spoken miss

- **WHEN** no entry scores at or above the threshold for "the Moon landing"
- **THEN** the orchestrator speaks "I couldn't find that episode." and nothing plays
- **AND** it does NOT fall back to the newest episode

#### Scenario: Ambiguous topic on a surface that cannot ask is a typed error

- **WHEN** an MCP client posts `play_audio` with `episode: "the seagulls"` and the match is ambiguous
- **THEN** the response is HTTP 404 `unknown_entity` whose message names the candidate titles, and nothing plays

### Requirement: A spoken list offers the newest unheard episodes

When the user asks what episodes of a programme there are ("what other More or Less episodes are there?", "what More or Less episodes have I not heard?"), the orchestrator SHALL obtain the programme's listing restricted to the edition of its cursor (the whole listing when there is no cursor), take the three newest entries with `heard: false`, speak them as "The newest ones you haven't heard are <title 1>, <title 2>, and <title 3>. Which one?" and open a follow-up window whose candidates are those three, so the reply resolves by the existing layered order. When fewer than three are unheard it SHALL name those it has; when none of the listed entries is unheard it SHALL speak "You've heard everything recent." and open no window. The list is not paged: a continued conversation is capped at one follow-up round, so "more" is not offered. On a programme that resolves only via Tier 3, or when the listing cannot be obtained, it SHALL speak "I can't list that programme's episodes." and open no window. The same request on a surface that cannot ask SHALL return the titles and pids in the result without opening a window. Each SPOKEN title SHALL be bounded so the list fits the TTS budget — a `<head>:` prefix shared by every named title is dropped, a question title is cut after its `?`, then at most eight words are spoken — while the follow-up candidate labels keep the complete title and the text reply on a surface that cannot ask keeps the full titles.

#### Scenario: The three newest unheard titles are spoken and offered

- **WHEN** the More or Less listing in the cursor's edition is `[E5 heard, E4, E3, E2 heard, E1, …]`
- **AND** the user says "what other More or Less episodes are there?"
- **THEN** the orchestrator speaks "The newest ones you haven't heard are <title E4>, <title E3>, and <title E1>. Which one?"
- **AND** a follow-up window opens with candidates `E4`, `E3`, `E1`
- **AND** replying "the last one" (or its title) plays `E1` by pid and names it

#### Scenario: Fewer than three unheard

- **WHEN** only `E3` is unheard in the listing
- **THEN** the orchestrator speaks "The newest one you haven't heard is <title E3>. Shall I play it?"
- **AND** a "yes" plays `E3`

#### Scenario: Every listed episode already heard

- **WHEN** every listed entry is `heard: true`
- **THEN** the orchestrator speaks "You've heard everything recent." and no window opens

#### Scenario: A Tier 3 programme cannot be listed

- **WHEN** the user asks for the episodes of a programme that resolves only via the Tier 3 brand path
- **THEN** the orchestrator speaks "I can't list that programme's episodes." and no window opens

#### Scenario: The list request on the MCP surface returns the titles

- **WHEN** an MCP client posts `list_episodes` with `{ "name": "more or less" }`
- **THEN** the response is HTTP 200 whose result carries `programme_id` and an `episodes` array of at most three `{ episode_pid, title }` entries, newest unheard first
- **AND** no follow-up window opens and nothing plays

