## Context

`crates/radiobox-orchestrator/src/spotify/mod.rs` currently builds search URLs as `?type=artist,album,playlist&limit=5&q=<urlencoded query>`. The freeform query goes through Spotify's relevance ranker, then `resolve_outcome` applies a fixed heuristic (artist-exact → Spotify-owned playlist → top album → fallback playlist).

The skill layer (`crates/radiobox-orchestrator/src/skills/spotify.rs`) calls a scoped LLM (`gemma4:e4b-mlx-bf16` on local Ollama) with `tools=[play_spotify]` and a system prompt that tells the model to extract a single `query` string. A regex fast-path catches "play X on spotify" and skips the LLM entirely.

Live testing on 2026-05-16 with real Spotify API + real Ollama (see the prototype that lived briefly at `src/bin/spotify-ranking-prototype.rs`, now deleted) showed three classes of mis-route:
1. "X by Y" with X = track name → artist exact-match wins, track is never considered.
2. "release radar" → Spotify has a low-popularity artist named "Release Radar" that the heuristic picks before the official playlist.
3. Genre/year intent ("some jazz from the 60s") is collapsed into a single blob and discarded.

Spotify's Web API supports field filters per the docs (`track:`, `album:`, `artist:`, `genre:`, `year:`) and per-request `type=` selection — but only if the orchestrator parses the utterance into typed fields before calling search. The LLM is already in the dispatch path, so this is a prompt+schema change, not a new service.

## Goals / Non-Goals

**Goals:**
- "Play running up that hill by placebo on spotify" plays Placebo's track, not their artist top-tracks context.
- "Play the white album by the beatles on spotify" plays the album when Spotify's catalog has it; falls back to the artist when it doesn't (the actual "White Album" is titled "The Beatles", which is a catalog issue out of scope here).
- "Play release radar on spotify" plays the Spotify-owned playlist, not the obscure artist of the same name.
- Bare queries ("blur", "charli xcx") continue to work via the artist-exact-match shortcut.
- Search URL is constructed deterministically from the LLM's structured fields — no string surgery on the freeform query.

**Non-Goals:**
- Fuzzy-matching common album nicknames (e.g. "white album" → "The Beatles"). That's a catalog/alias problem, separate change.
- Re-introducing a regex fast-path. Latency from one scoped LLM call is acceptable today; revisit if production traces show otherwise.
- Multi-result disambiguation (e.g. "did you mean A or B?"). The picked result remains a single deterministic outcome from the heuristic.
- Spotify radio / "More like this" — only direct search.

## Decisions

### Decision 1: LLM emits structured fields, orchestrator builds the query

**Choice:** Extend `play_spotify` to take optional `track`, `album`, `artist`, `playlist`, `genre`, `year` fields plus a fallback `query`. The Rust search builder serialises these into Spotify's `q=field:value` syntax and selects `type=` to match.

**Alternatives considered:**
- *Have the LLM emit the raw Spotify query string directly.* Rejected — pushes Spotify-specific syntax knowledge into a prompt that's hard to test, and any quoting bug becomes the LLM's problem instead of Rust's.
- *Keep the single `query` field, then post-process in Rust to detect "X by Y".* Rejected — needs another regex pass that the LLM is already better at, and "by" is ambiguous (e.g. "songs by the sea" is a playlist, not "X by Y").
- *Do two API calls (search type=track first, then type=album as fallback).* Rejected — doubles the round-trip and Spotify's relevance still doesn't know what the user wanted.

**Rationale:** Putting the parsing in the LLM is cheap (gemma4:e4b is already warm and called on every Spotify utterance). The LLM is good at structured JSON output with explicit field names. The Rust builder stays simple, deterministic, and testable.

### Decision 2: `type=` is derived from the dominant field, not multi-typed

**Choice:** When the LLM emits `track:X artist:Y`, send `type=track`. When it emits `album:X artist:Y`, send `type=album`. When only `artist` is set, send `type=artist,album,playlist` (current behaviour). When only `playlist` is set, `type=playlist`. When only `genre` or `year`, `type=track,album` (genre/year filters apply to both).

**Alternatives considered:**
- *Always send all four types (`artist,album,playlist,track`) and re-rank in Rust.* Rejected — wastes API quota and ranking heuristics can't beat Spotify's own relevance when the type is already narrowed.
- *Let the LLM emit `type=` directly.* Rejected — leaks API detail to the prompt and the type is mechanically derivable from which fields are set.

**Rationale:** Spotify's relevance ranker is good *within* a single result type. Narrowing the type means the top result of that page is the right one to pick, removing most of the heuristic cascade.

### Decision 3: `ContextKind::Track` and track playback via `uris=[...]` not `context_uri`

**Choice:** Add `ContextKind::Track`. `play_context` switches on kind: for `Track`, `PUT /v1/me/player/play` with `{"uris": ["spotify:track:..."]}` (one-track context). For `Album`/`Playlist`/`Artist`, keep `{"context_uri": "..."}`.

**Alternatives considered:**
- *Resolve track → containing album, play that.* Rejected — user said "running up that hill", playing the whole album is a different ask.
- *Always use `uris=[...]`.* Rejected — loses Spotify's playlist/album auto-queue (next track plays after this one), which is the natural ack for music playback.

**Rationale:** Spotify's player API has two play modes for a reason. Single-track requests should play the track and stop; album/playlist requests should keep queueing. This matches user expectations.

### Decision 4: Heuristic rewrite — explicit type first, then current fallback

**Choice:** New `resolve_outcome`:
1. If LLM emitted `track`, pick top track from `type=track` results.
2. If LLM emitted `album`, pick top album from `type=album` results.
3. If LLM emitted `playlist`, pick top playlist (prefer `owner.id = "spotify"`, else top).
4. If LLM emitted `artist` only, run current heuristic (artist-exact → Spotify-owned playlist → top album → fallback).
5. If LLM emitted nothing (parse failure / freeform `query` only), run current heuristic on the freeform results.

**Alternatives considered:**
- *Always require an LLM field; error if none present.* Rejected — losing the current fallback would regress on utterances the new prompt doesn't handle yet.

**Rationale:** This preserves today's behaviour exactly when the LLM emits no fields, and only changes behaviour when the LLM is confident enough to commit to a type.

### Decision 5: Drop the regex fast-path for now

**Choice:** Remove `extract_query_fast_path` and route all utterances through the scoped LLM.

**Alternatives considered:**
- *Keep the fast-path, but extend it to detect "X by Y" and emit structured fields.* Rejected — duplicates parsing logic between regex and LLM; the regex would lag the prompt updates.

**Rationale:** The fast-path was a ~5s warm / ~28s cold-Ollama saving. The user's primary complaint is correctness on "X by Y", which the fast-path mis-handles. If post-deployment traces show the LLM hop is too slow, re-add the fast-path for the pure "play X on spotify" shape (no "by") and route everything else through the LLM.

## Risks / Trade-offs

- **LLM field-extraction reliability** — gemma4:e4b may emit malformed JSON, mix field semantics ("running up that hill" → `artist`), or refuse. **Mitigation:** When the LLM emits no usable fields, fall back to the current freeform heuristic (Decision 4, step 5). Worst case: parity with today's behaviour. Add a few canary cases to the spotify corpus transcripts test (`crates/radiobox-asr-client/tests/spotify_corpus_transcripts.rs`) to catch regressions early.

- **"by" parsing ambiguity** — "songs by the sea" is a playlist or album title, not `track:songs artist:"the sea"`. **Mitigation:** Prompt the LLM with explicit examples of "X by Y" where Y is plausibly a known artist vs. just preposition use. Verify with a small targeted corpus before rollout.

- **Spotify catalog gaps** — "white album by the beatles" still fails because Spotify titles it "The Beatles". **Mitigation:** Out of scope here; flag for a separate alias-map change. The new approach is no worse than current.

- **Latency regression on the canonical "play X on spotify" shape** — removing the fast-path adds one warm Ollama hop (~5s p50). **Mitigation:** Acceptable for now; re-add a narrower fast-path (no "by" in utterance) later if traces justify it.

- **Schema change to `play_spotify`** — picker/aggregator tooling references the old `(query, heard_text)` shape. **Mitigation:** Since SpotifySkill is not in the picker corpus or aggregator tool union (per `skill-routing`), the blast radius is the scoped Spotify prompt only. Tests at `crates/radiobox-orchestrator/src/skills/spotify.rs` already pin the schema shape — they'll need updating.

## Migration Plan

1. Land schema, prompt, and search-builder changes behind no flag — the change is internal to the scoped Spotify dispatch path. (No deployed consumers depend on the old `query` blob shape per [feedback_no_backward_compat].)
2. Update unit tests (`crates/radiobox-orchestrator/src/spotify/tests.rs`, `crates/radiobox-orchestrator/src/skills/spotify.rs`) to cover the new search-URL shapes and the resolve-outcome cascade.
3. Deploy to UTM (`make deploy-utm`) and run the four canonical utterances live:
   - "play running up that hill by placebo on spotify"
   - "play the white album by the beatles on spotify"
   - "play blur on spotify"
   - "play release radar on spotify"
4. Compare outcomes against pre-change behaviour. If all four meet expectations, deploy to Pi.

**Rollback:** Revert the change; the old freeform behaviour is fully restored (no schema migration required).

## Open Questions

- Do we want a separate `kind` hint field from the LLM (e.g. `"track" | "album" | "playlist" | "artist"`) instead of deriving it from which fields are set? Cleaner contract but redundant.
- Should the LLM be allowed to emit *multiple* tracks (e.g. "play running up that hill and song 2") → `uris=[track1, track2]`? Out of scope here, but the `play_context` shape could allow it.
