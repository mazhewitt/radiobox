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

The resolver SHALL expose `GET /programmes/:programme_id/episodes` for programmes in the RSS catalog, returning the programme's episodes newest-first, at most 50, each carrying `episode_pid`, `title`, `subtitle`, `published_at`, `duration_s`, `heard`, and `resume_from_s` (`null` when there is none). The optional query parameter `edition_of=<episode_pid>` SHALL restrict the list to episodes of the same edition as that anchor, where "same edition" means the same pid prefix and a duration within a band around the anchor's duration. A programme id with no RSS feed SHALL return HTTP 404 with `error.kind: "unknown_entity"`; feed failures SHALL use the existing `upstream_bad` mapping. The listing does not require the VPN.

#### Scenario: Listing a programme returns newest-first with flags

- **WHEN** the orchestrator requests `GET /programmes/b006qshd/episodes` after the newest episode was heard yesterday
- **THEN** the response is HTTP 200 with `episodes[0].heard: true` and every other entry's `heard` reflecting the memory
- **AND** entries are ordered by `published_at` descending and number at most 50

#### Scenario: Edition filter keeps the list to the anchor's edition

- **WHEN** the More or Less feed interleaves 28-minute Radio 4 episodes (`m0…` pids), 9-minute World Service episodes (`w3ct…` pids) and 6-minute bonus items (`p0…` pids)
- **AND** the orchestrator requests the listing with `edition_of=<a Radio 4 episode pid>`
- **THEN** every returned episode has an `m0…` pid and a duration in the Radio 4 band
- **AND** no World Service or bonus items are returned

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

- **WHEN** the episode listing request fails or times out
- **THEN** the newest episode plays from the start as before this capability
- **AND** the failure is logged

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
