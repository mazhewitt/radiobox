## MODIFIED Requirements

### Requirement: Bare play utterances route by catalog index probe, not by the picker

For an utterance shaped like a play command that no regex claim matched, the orchestrator SHALL probe the resolver's catalog-match endpoint before consulting the picker. A match at or above 0.9 SHALL route to `BbcSkill` with the matched programme's title (the title, not the PID: the spoken confirmation is formatted from it, and it re-scores to the same catalog entry). Every other outcome — a match below the threshold, no match, or a probe failure — SHALL fall through to the picker path byte-identically to a turn that issued no probe.

The probe is a single local HTTP call and SHALL be strictly optional: a non-200 response, a timeout, a connection error, or an unparseable body SHALL fall through to today's picker path so that a new orchestrator running against an older resolver degrades to current behaviour rather than stranding the turn.

The probe covers both the podcast directory and the supplementary programmes index (see `content-resolution-service`). A confident hit from either corpus means "this is a BBC on-demand programme" and is acted on identically — on-demand by title, never live, never by PID; the response's `source` is recorded on the span and does not change routing.

**Deferred: the Spotify elimination default.** Routing a no-match subject to Spotify would be decided by elimination — no BBC match, therefore music. That is a default, not an identification, and it is only sound once "no BBC match" is trustworthy. Covering the programmes index closes the known directory gaps (`Today`, `PM`, `The World at One`), but an index miss is still evidence that a title is not currently available on the BBC, never proof that it does not exist there, so the elimination default is still NOT enabled: the ≥0.9 fast path is the whole of the shipped behaviour, and enabling the default is its own change. Until then `project_spotify_disambiguation` stands unchanged: Spotify remains absent from the picker's advertised option set, and generic music requests still fall through to the picker.

The probe SHALL run only for utterances shaped like a play command (a leading `play`, `put on`, `stick on` or `listen to` followed by a non-empty subject), and SHALL probe the subject rather than the whole utterance. Every other utterance skips it without issuing a request. A subject that is a bare episode-stepping phrase — one matching the stepping pattern `BbcSkill` claims with ("play the next episode", "the one before") — SHALL also skip the probe, in every playback state: the phrase is a cursor command, never a title, so the turn goes where it would have gone with no probe (the stepping claim when BBC on-demand is current, otherwise the picker). The guard reuses the stepping pattern itself rather than a copy, and the accepted cost is that a programme whose title is exactly such a phrase ("The Next Episode") is not reachable by that bare name. Turns routed this way SHALL record `route_path` as `index_probed` — `claimed` and `picker_routed` both misdescribe it. The probe's outcome and score are carried on the `orch.catalog_probe` span (see `latency-observability`), which is what makes the 0.9 threshold re-tunable from real data.

#### Scenario: A strong catalog match routes to BBC without the picker

- **WHEN** the user utters "play more or less"
- **AND** the catalog-match probe returns that programme with score ≥ 0.9
- **THEN** the turn routes to `BbcSkill` with the matched title
- **AND** no skill-picker LLM call is issued
- **AND** `route_path` is recorded as `index_probed`
- **AND** the spoken confirmation names the title, never the PID

#### Scenario: The probe runs only on play-shaped utterances

- **WHEN** the utterance does not begin with a play verb (e.g. "what's the weather")
- **THEN** no catalog-match request is issued at all
- **AND** routing proceeds exactly as it does today

#### Scenario: The probe queries the subject, not the utterance

- **WHEN** the user utters "play more or less"
- **THEN** the probe query is `more or less`, not the full utterance

#### Scenario: A below-threshold or no-match probe falls through to the picker

- **WHEN** the user utters "play billie eilish" (or any play-shaped utterance no regex claims)
- **AND** the catalog-match probe returns no match, or a match below 0.9
- **THEN** routing falls through to the picker (or aggregator) exactly as before
- **AND** no turn is routed to Spotify by elimination

#### Scenario: Probe failure falls through to the picker

- **WHEN** the catalog-match probe times out, errors, or returns a non-200 response
- **THEN** the turn falls through to the picker path unchanged
- **AND** the turn is not failed or refused on account of the probe

#### Scenario: A programmes-index title routes by the probe

- **WHEN** the user utters "play the world at one"
- **AND** the catalog-match probe returns `b006qptc` from the programmes index with score ≥ 0.9
- **THEN** the turn routes to `BbcSkill` on-demand with the matched title
- **AND** no skill-picker LLM call is issued
- **AND** `route_path` is recorded as `index_probed`

#### Scenario: A bare stepping phrase never takes a probe hit

- **WHEN** the user utters "play the next episode" while live radio is current, while Spotify is current, or with nothing remembered
- **THEN** no catalog-match request is issued
- **AND** the turn is not routed to the programme "The Next Episode" by the probe
- **AND** it goes where it would go with no probe (here, the picker)

#### Scenario: The stepping guard tests the probed subject, not the utterance

- **WHEN** the user utters "listen to the next episode" or "stick on the next episode"
- **THEN** the extracted subject "the next episode" matches the stepping pattern
- **AND** no catalog-match request is issued
