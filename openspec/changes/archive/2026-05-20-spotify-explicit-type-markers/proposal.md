## Why

The S4 Spotify ship landed structured-field search (`track`, `album`, `artist`, `playlist`, `genre`, `year`), `ContextKind::Track` with `uris=[...]` playback, and the regex claim on `\b(spotify|album|track|artist|playlist)\b`. So in principle a family member can say "play Mr Brightside by the Killers on Spotify" and the right thing happens.

In practice, the four phrasings the family actually uses haven't been pinned down by fixture tests, and the scoped LLM prompt still resolves `play X by Y` via lexical-cue guessing ("song-title shape vs album-shape") with the fallback "when in doubt, prefer `track`". When the user explicitly says "the **track** Wet Dream by Wet Leg", "the **album** Sam's Town", or "the **playlist** Best of the Killers", that explicit noun is currently filler the prompt tells the LLM to strip — it isn't treated as a definitive type signal. That's a coin flip on phrasings the family will use daily.

This change tightens routing for explicit type markers and locks the four representative family phrasings into the spec with fixture coverage, so they stop drifting with prompt edits. Phase 3 (on-VM containers); affects Pi + UTM via the existing librespot Quadlet.

## What Changes

- **Explicit type markers in the scoped `play_spotify` prompt** — when the utterance contains `the track <X>` (or `<X> track`), `the album <X>` (or `<X> album`), or `the playlist <X>` (or `<X> playlist`), the LLM SHALL emit the matching structured field with no lexical guessing. The marker noun itself is stripped from the field value.
- **Same rule mirrored into `SPOTIFY_PROMPT_FRAGMENT`** so the ASR-degraded aggregator path (`dispatch_play_spotify`) gives the same routing.
- **Track-by-artist routing without "on Spotify"** — utterances like `play the track Wet Dream by Wet Leg` are already claimed by the `track` keyword in the existing claim regex; spec covers this no-`spotify`-keyword case explicitly.
- **Fixture tests** for the four family phrasings (album-by-name, track-by-artist, named-playlist, explicit-track-by-artist) covering the `tool_call → search_structured → ContextKind` path.
- **Stale scratch note closed** — `.scratch/spotify-deferred-followups/README.md` "Single-track playback" section is superseded by this change (the `SearchOutcome` extension was already done; only the disambiguation rule + tests remained).

No new tool, no new endpoint, no schema change to `play_spotify`. Pure prompt + test work plus a spec scenario.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `spotify-playback`: add scenarios pinning the explicit-type-marker behaviour and the no-`spotify`-keyword track-by-artist case to the existing "Voice-initiated Spotify track, album, artist, and playlist playback" requirement.

## Impact

- **Code**: `crates/radiobox-common/src/skill_prompts.rs` (`SPOTIFY_PROMPT_FRAGMENT`, `play_spotify_schema` field descriptions); `crates/radiobox-orchestrator/src/skills/spotify.rs` (`SPOTIFY_SCOPED_SYSTEM_PROMPT`).
- **Tests**: new fixture cases in `crates/radiobox-orchestrator/src/spotify/tests.rs` covering each of the four family phrasings against a wiremock Spotify; prompt-shape unit tests in `skills/spotify.rs::tests` to keep the new prompt rules from drifting.
- **Spec**: `openspec/specs/spotify-playback/spec.md` — add scenarios under the existing playback requirement.
- **Scratch**: archive or remove the "Single-track playback" section of `.scratch/spotify-deferred-followups/README.md`.
- **Deployment**: none. No container changes, no token changes, no schema bump.
- **Runtime risk**: prompt edits could degrade other phrasings. Mitigated by keeping the existing "X by Y → prefer track" fallback rule (the explicit-marker rule is purely additive — it only fires when the marker noun is present).
