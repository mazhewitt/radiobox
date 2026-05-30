# Spotify podcasts: add "latest episode" override

Status: ready-for-agent
Reported: 2026-05-30
Reporter: mazda (surfaced during /opsx:apply add-spotify-podcasts UTM verification)

## What happened

`add-spotify-podcasts` shipped Connect-side resume semantics: when the
user says "play the podcast Hard Fork", the orchestrator dispatches
`{"context_uri": "spotify:show:<id>"}` and Spotify Connect resumes
wherever the kitchen account left off.

On UTM verification with a kitchen account that had never played the
show, Connect's resume heuristic picked the very first / intro episode
("What's a Hard Fork?", 2022) rather than the most-recent episode the
user expected. The user's intent on "play the podcast X" is almost
always "the latest" — episodic content is consumed forward, not
backward through the back catalogue.

The proposal explicitly listed this as deferred:

> Out of scope for this slice (deferred):
> - Explicit "latest" override ("play the latest Hard Fork on spotify")
>   — would need `/v1/shows/{id}/episodes?limit=1` and play a
>   `spotify:episode:<id>` URI instead of a show context.

UTM testing showed the "first listen" default is wrong often enough
in practice that this should be the next slice, not a someday-maybe.

## Proposed scope

Add a small follow-up OpenSpec change (`add-spotify-podcast-latest`):

1. After the `type=show` search resolves a show, issue
   `GET /v1/shows/{show_id}/episodes?limit=1` to fetch the most recent
   episode metadata.
2. Dispatch `{"uris": ["spotify:episode:<latest_id>"]}` instead of
   `{"context_uri": "spotify:show:<id>"}`. This is a single-episode
   play — Connect won't auto-advance to the next episode on completion
   (matches user intent: "play THIS episode").
3. Keep the show-context path available behind an explicit "resume"
   marker? (Open question — see below.)

The total wire-cost is one extra Spotify API call per podcast play.
No new auth scopes — `user-modify-playback-state` already covers
`/v1/me/player/play` with episode URIs.

## Open questions to resolve in the proposal

1. **Default semantics**: should "play the podcast X" default to
   *latest episode* (proposed) or stay as *Connect resume* (current)?
   The UTM verification says latest. Decision likely already made.
2. **Resume override**: do we need a separate utterance for the
   resume-semantics path ("resume hard fork", "continue hard fork")?
   The household might never want resume — wait for the family to ask.
3. **What does "latest" mean for shows with weekly compilations vs
   daily news?** The API's most-recent episode is whatever Spotify
   ranks as `position 0` in the show's `/episodes` list — accept that
   as the contract, don't try to over-engineer.
4. **Search-quality bug discovered alongside this**: when the LLM
   leaves "latest" in the `show` field ("play the latest hard fork on
   spotify" → `show="latest hard fork"`), Spotify's search matched
   `Hard Fork AI` instead of `Hard Fork`. The scoped prompt should
   teach the LLM to strip "latest" / "newest" / "the" filler from the
   `show` field the way it already does for `track`/`album`/`playlist`.
   Roll this into the same follow-up, since "play the latest X
   podcast" is the natural way to request the new behaviour.

## Don'ts

- Don't bundle this back into `add-spotify-podcasts` — that slice is
  done, tested, and ready to archive. Scope creep would muddy the
  spec deltas.
- Don't add the `user-read-playback-position` scope — we don't need
  resume-position read-back to implement "latest" (we're picking
  position 0 of the show's episode list, not reading user history).
- Don't try to support "yesterday's hard fork" / "the episode about
  X" in this slice — episode-N lookup and content-based episode
  search are separate problems and were also deferred in the
  original proposal.

## Related

- `openspec/changes/add-spotify-podcasts/` (archived after this scratch
  was filed) — the slice that shipped Connect-resume semantics.
- `crates/radiobox-orchestrator/src/spotify/search.rs` —
  `resolve_outcome` show branch is the natural insertion point for
  the extra `/shows/{id}/episodes` call.
- `crates/radiobox-orchestrator/src/spotify/playback.rs` —
  `play_context` currently uses `context_uri` for `Show`; the latest
  override would dispatch as a `Track`-shaped `uris=[<episode_uri>]`
  body instead.
- UTM verification activations (Hard Fork → "What's a Hard Fork?",
  2026-05-30) confirmed the resume-heuristic issue empirically.
