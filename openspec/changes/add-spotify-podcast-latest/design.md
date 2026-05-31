# Design: add-spotify-podcast-latest

## Context

`add-spotify-podcasts` is archived and shipped Connect-resume semantics: the spec requirement "Spotify show playback dispatches via show context URI for Connect-side resume" mandates `{"context_uri": "spotify:show:<id>"}` and explicitly forbids calling `/v1/shows/{id}/episodes`. UTM verification showed Connect resumes the oldest episode on a never-played show, which is the wrong default for episodic content. This change reverses that requirement.

The play path is three composed Spotify client calls in the skill handler:

```
play_spotify_handler
  ├─ search_structured(q)            → SearchResult { uri, name, kind }
  ├─ lookup_device_by_name("Radiobox")
  └─ play_context(uri, kind, device)
```

`resolve_outcome` (inside `search_structured`) is a pure function over the parsed search response — no I/O, no client handle. `play_context` is a pure URI dispatcher: transfer to the device, then start one *known* URI (`uris=[...]` for `Track`, `context_uri` for everything else). The skill handler is the only layer that holds intent and composes primitives.

There are two near-identical copies of that composition: `SpotifySkill::play_spotify_handler` (regex-claim path) and the free function `dispatch_play_spotify` (aggregator / ASR-degraded safety net). They differ only in how they obtain the client/provider/listen-window handles and in `via`/`heard_text` plumbing; the middle is copy-paste, including the `map_spotify_error` / `map_spotify_error_ctx` and `speak_*_failure` pairs.

## Goals / Non-Goals

**Goals**
- "play the podcast X" plays the most-recent episode by default.
- Keep search a pure resolver and `play_context` a pure dispatcher.
- Write the show→episode expansion once, not in both handler copies.

**Non-Goals**
- A "resume X" / "continue X" utterance — deferred until the family asks (single household, no demand signal yet).
- Specific-episode lookup ("yesterday's hard fork", "the episode about X") — separate problem.
- Reading user playback position (`user-read-playback-position` scope) — not needed; we pick position 0 of the episode list.

## Decision 1: Episode-expansion policy lives in the skill handler

**Context:** "latest vs resume" is a policy decision that depends on intent (the utterance, a future "resume" marker). The mechanism (one `/v1/shows/{id}/episodes` GET) is separable from the policy.

**Options considered:**
- **In `play_context` (playback control).** Tempting — "how to start a show" feels like playback semantics. But `play_context` deliberately has no intent; it gets `(uri, kind, device)`. Putting the lookup there forces a content-fetch inside a "start this exact URI" contract and makes every show play *silently* become an episode play, foreclosing ever exposing resume.
- **In `search_structured` (search resolution).** `resolve_outcome` is a pure function with no client handle, so the episodes call would bolt onto `search_structured`, turning "search" into "search **and then** fetch episodes" — concern-bleed.
- **In the skill handler (chosen).** The handler already orchestrates multiple client calls and is the only layer with access to intent.

**Decision:** After search returns `kind == Show`, the handler calls a new `latest_episode(show_id)` primitive and plays the returned episode. The "latest vs resume" branch point is the handler.

**Consequences:** Search and `play_context` stay pure. The future resume marker has a natural home. One extra API call per podcast play (accepted — see Risks).

## Decision 2: New `ContextKind::Episode` for the dispatch body shape

**Context:** Spotify rejects a `context_uri` body on a single `spotify:episode:` URI (HTTP 400), exactly as for tracks. The episode URI needs the `uris=[...]` shape.

**Decision:** Add `ContextKind::Episode`; `play_context` dispatches it via `{"uris": ["spotify:episode:<id>"]}` (same arm as `Track`); `Show` keeps `context_uri` (still used by the fallback path).

**Consequences:** This is the one legitimate playback-layer change — the body shape. Single-episode play also means Connect won't auto-advance, matching "play THIS episode".

## Decision 3: Refactor the two handler copies into one shared helper

**Context:** Without dedup the show→episode branch (and its tests) would be duplicated across `play_spotify_handler` and `dispatch_play_spotify`.

**Options considered:**
- **Merge the two entry points entirely.** Rejected — one is a `&self` method on the skill, the other a free function reading `ctx.state`; forcing a single entry point adds indirection for no gain (`feedback_no_overengineering`).
- **Extract only the shared middle (chosen).** Pull the resolve → device-lookup → play composition (and the new show→episode branch) plus the shared error mapping into one helper that takes the client/provider/listen-window handles; leave the two entry points as thin wrappers.

**Decision:** Extract the genuinely-shared middle; keep two thin entry points.

**Consequences:** The new branch is written once. Existing skill tests must stay green across the refactor (pure-refactor checkpoint before wiring policy).

## Decision 4: Strip recency filler from the `show` field

**Context:** "play the latest X" is the natural way to ask for the new behaviour. Leaving "latest" in the field mis-matched Spotify search ("Hard Fork AI" instead of "Hard Fork") during UTM verification. The scoped prompt already strips filler for other fields.

**Decision:** Extend the prompt's filler-stripping rule so "latest"/"newest"/"the" are stripped from the `show` field; mirror it into the aggregator `SPOTIFY_PROMPT_FRAGMENT` for parity.

## Risks / Trade-offs

- **One extra API call per podcast play.** Accepted: a single `/v1/shows/{id}/episodes?limit=1` GET; no new auth scope (`user-modify-playback-state` already covers episode-URI play).
- **`latest_episode` could fail or return empty** (show with no episodes, 5xx). Fall back to the show `context_uri` (the old resume behaviour) rather than failing the play — degrade gracefully.
- **"Latest" is whatever Spotify ranks position 0** for daily vs weekly shows. Accepted as the contract; no compilation-detection over-engineering.

## Migration Plan

No deployed consumers depend on resume semantics (the podcasts slice was verified, not lived-in). The "Spotify show playback dispatches via show context URI for Connect-side resume" requirement is removed; show-context dispatch is retained only as the failure fallback. Migrate the `play_context_show_uses_context_uri_body` test (Show is now the fallback shape, not the default) in the same change. No shim.

## Open Questions

None blocking. Resume override and specific-episode lookup are explicitly deferred (Non-Goals).
