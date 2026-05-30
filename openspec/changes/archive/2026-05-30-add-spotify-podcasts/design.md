## Context

The `spotify-playback` capability already covers a clean, field-structured search cascade for music: `StructuredQuery` carries `track`/`album`/`artist`/`playlist`/`genre`/`year`, the search builder picks `type=` based on which field is set, and `resolve_outcome` picks a top result and dispatches via `PUT /v1/me/player/play`. Volume, next/previous, restart, and time-based seek already work for shows because they are device-level, not content-level.

The BBC `podcasts` capability covers BBC Sounds programmes via a separate skill (`play_audio`) and a tier1 RSS catalog (`resolver/podcasts.yaml`) with tier3 browser fallback. It does not (and is not designed to) cover non-BBC podcasts like Hard Fork, The Daily, or Pivot.

The kitchen Pi runs librespot as a Spotify Connect receiver under its own kitchen-dedicated Premium account (see project memory `kitchen_spotify_account`). That account accumulates listening state independently of any family member's personal account.

This change extends the music skill to also serve `type=show` searches and play `spotify:show:<id>` contexts, using Spotify Connect's built-in resume behaviour rather than constructing episode URIs.

Affected code lives in `crates/radiobox-orchestrator/src/skills/spotify.rs` (skill surface) and `crates/radiobox-orchestrator/src/spotify/` (`search.rs`, `types.rs`, possibly `playback.rs`).

## Goals / Non-Goals

**Goals:**

- A voice-only path from "play the podcast Hard Fork" or "play Hard Fork on spotify" to playback on the Radiobox Connect device, with Spotify resuming the show at the correct episode/position for the kitchen account.
- Parity on the ASR-degraded aggregator path, matching the existing explicit-marker scenario in `spotify-playback`.
- A clear, learnable routing rule between BBC podcasts (no marker, name only) and Spotify podcasts (the word `podcast` or `on spotify`).
- Zero operator action: no new auth scope, no new YAML, no Quadlet changes, no `make spotify-auth` re-run.

**Non-Goals:**

- "Play the latest Hard Fork on spotify" with a deliberate latest-override semantic.
- Specific-episode lookup ("episode 47 of <X>", "yesterday's <X>").
- A curated Spotify show catalog (deferred until the family has a stable favourites list).
- Routing decisions based on whether a show happens to be in BBC's `podcasts.yaml`.
- Reading resume positions back via Web API (no `user-read-playback-position` scope).
- BBC capability reshaping. The `podcasts` capability stays BBC-only; this slice only adds a one-paragraph scope clarification.

## Decisions

### Decision 1: Use `spotify:show:<id>` context, not `spotify:episode:<id>`, for play dispatch

`PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}` delegates resume to Spotify Connect, which mirrors the mobile-app behaviour: most-recent episode on first listen for the account, exact-position resume on subsequent listens, automatic jump to the next episode when the previous one is complete.

**Alternative considered**: fetch `GET /v1/shows/{id}/episodes?limit=1` and play `spotify:episode:<id>` for an explicit "always latest" semantic.
**Rejected because**: (a) "play <show>" almost always means resume in a household podcast surface — kids don't want to be jolted back to the latest episode mid-series; (b) one fewer API call per dispatch; (c) "latest" can be added later as an explicit modifier ("play the latest <X> on spotify") without disturbing the default path.

### Decision 2: `podcast` joins the claim regex; `show` and `episode` do not

New claim regex: `\b(spotify|album|track|artist|playlist|podcast)\b`.

`show` is rejected as a claim trigger because it false-matches "show me the weather", "show me the news", and similar imperative forms common in the family corpus. `episode` is deferred because it has no useful surface without specific-episode-lookup support (which is out of scope).

`show` and `episode` can still appear as marker nouns adjacent to a name in a future slice (e.g., `episode 47 of <X>`) without being claim triggers; the marker-noun rule is independent of the claim rule.

### Decision 3: Marker-noun extraction follows the existing album/track/playlist pattern verbatim

The scoped LLM extractor's prompt and the deterministic post-validation rule both gain a `podcast` entry alongside `album`, `track`, `playlist`:

- `the podcast <X>` → `show = "<X>"` (marker stripped)
- `<X> podcast` → `show = "<X>"` (marker stripped)
- `the <X> podcast` → `show = "<X>"` (marker stripped)

The `by <Y>` clause does not apply — podcasts don't usually have an "artist" the way music does, and "by" inside a show name is content (e.g., "Reply All" has no "by"). If the user says "the podcast hosted by Casey Newton", the LLM should treat the trailing clause as part of the show name and let Spotify's search handle the fuzziness; we do not add a `host` field.

### Decision 4: BBC vs Spotify routing — marker forces Spotify, no resolver cross-check

When the `podcast` marker (or `on spotify`) is present, the orchestrator dispatches to `play_spotify` unconditionally. The resolver does not consult `resolver/podcasts.yaml` to see if the show happens to also exist on BBC. The marker is treated as a behavioural signal (the user wants the resume semantics Spotify provides) rather than a provider tag (the user wants whichever provider has it).

**Alternative considered**: fall back from Spotify to BBC when the Spotify search returns zero results AND the name matches a BBC tier1 catalog entry.
**Rejected because**: cross-provider fallback re-introduces the ambient ambiguity the explicit-marker rule is designed to eliminate. A user who says "play in our time podcast" and gets nothing has signalled clearly enough that they want Spotify; failing loud ("I couldn't find <X> on Spotify") is more learnable than silent rerouting. They can retry as "play in our time" if they want BBC.

### Decision 5: Aggregator-path parity uses the same rule verbatim

The aggregator (ASR-degraded safety-net) path was previously updated to apply the explicit-marker rule for `album`/`track`/`playlist` (per the existing `spotify-playback` requirement). The `podcast` marker extends the same parity scenario. The `dispatch_play_spotify` function reads the `show` field exactly as it reads `album` or `track`, then follows the same `search_structured` → `play_context` path.

### Decision 6: `podcasts` capability gets a scope clarification, not a structural change

Add a single requirement to `podcasts/spec.md` stating the capability is BBC-only and that the voice marker noun `podcast` routes to the Spotify capability, not this one. No BBC-side behaviour changes. This prevents future readers from assuming `podcasts` is the canonical home for all podcast surfaces.

## Risks / Trade-offs

**Risk: Spotify show search quality on partial/heard names.**
Mitigation: pick top result and play it. If wrong, user retries with a more specific name or uses `on spotify` with a fuller phrasing. The existing music-search empty-results handling ("I couldn't find anything for <query>") already covers the zero-result case verbatim — no new code path.

**Risk: kitchen account has no follow/history on a show the user has never played on the kitchen device.**
Mitigation: Spotify Connect's documented behaviour for show contexts with no history is to start the most-recent episode. This is the natural "first listen" behaviour and matches user intent. No code path required.

**Risk: A show name collides with a track/album/artist/playlist name (e.g., "Pivot" is a band and a podcast).**
Mitigation: the marker noun is the disambiguator. `play pivot on spotify` (no marker) routes to the music search (artist/album/playlist cascade); `play the pivot podcast on spotify` routes to `type=show`. The user has a clear escape hatch in either direction.

**Risk: "in our time podcast" stops working as a BBC route.**
Mitigation: this is by design (Decision 4). It is a learnable behaviour change for the household. The unmarkered form "play in our time" continues to route to BBC unchanged. Risk acceptance is encoded in the spec scenario.

**Risk: Spotify Connect rejects show contexts on a free account.**
Mitigation: kitchen account is Premium (project memory `kitchen_spotify_account`). No code branch for free-tier behaviour.

**Risk: Marker-noun extraction in the scoped LLM regresses on the existing album/track/playlist surface.**
Mitigation: extend the existing snapshot fixtures (level4) with a podcast-marker fixture alongside the existing album/track ones. The level4 corpus is the regression net.

## Migration Plan

No migration required. The change is additive:

- Existing utterances with `spotify` / `album` / `track` / `artist` / `playlist` markers continue to route identically.
- New utterances with `podcast` marker or "on spotify" with a show-shaped name newly route to `type=show`.
- The orchestrator container is rebuilt and redeployed via the normal `make deploy-pi` / `make deploy-utm` path. No Quadlet or Ansible changes.
- The Spotify refresh token on disk continues to work; no scopes have changed.

Rollback: revert the orchestrator image. The change is contained to the orchestrator process; no persistent state is touched.

## Open Questions

None. Both routing-rule and resume-semantics questions were resolved during the explore phase.
