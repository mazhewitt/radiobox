## MODIFIED Requirements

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
