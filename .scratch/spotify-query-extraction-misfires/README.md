# Spotify scoped-LLM query extraction may misfire on awkward phrasings

Status: needs-info (re-triaged 2026-06-14 — genuinely blocked on real-usage data, not stale)

## Triage (2026-06-14)

Code refs confirmed present and accurate: `extract_query_fast_path` and
`SPOTIFY_SCOPED_SYSTEM_PROMPT` both still live in
`crates/radiobox-orchestrator/src/skills/spotify.rs`; the activations buffer still
records `intent.args`. Nothing to fix in code yet — this is a watch-and-iterate
data item with no observed regression. **Next step (Pi-gated):** pull ~100+ Spotify
LLM-fallback activations off the active host, tabulate (transcript, extracted_query),
and only then decide whether to widen the regex or tighten the scoped prompt. Stays
needs-info until that sample exists.
Reported: 2026-05-15
Reporter: mazda (parked as 13.1 at the close of `openspec/changes/add-spotify-playback`)

## What

`SpotifySkill::dispatch` has two paths to a clean search query:

1. **Fast-path regex** (`extract_query_fast_path`) — covers "play X on spotify" in <1ms, hits ~all canonical utterances.
2. **Scoped LLM fallback** — `gemma4:e4b` chat with `SPOTIFY_SCOPED_SYSTEM_PROMPT` and tools `[play_spotify]`. Runs for anything the regex misses (filler words, "could you put on X on Spotify please", etc.).

The scoped prompt was tuned blind during S4 ship. We don't yet know what the LLM picks for the long tail of paraphrases that hit the fallback. There's no telemetry shouting at us, but there's also no positive evidence the extracted queries are clean.

## Signal to look for

The activations buffer records `intent.args` on every Spotify turn. For Spotify dispatches that went through the LLM fallback (i.e. `route_path=claimed`, `intent.skill=spotify`, but the fast-path regex would not have matched the transcript), compare the LLM-extracted `query` against the raw transcript:

- Query contains stop words like "could", "please", "would you" → prompt didn't strip filler.
- Query swallows the verb ("play X") → prompt didn't strip the imperative.
- Query is shorter than the user's intent ("blur" when they said "blur the band") → fine, that's the point.
- Search succeeded but on the wrong entity — already covered by the 4-step heuristic; this issue is upstream of that.

The pi/UTM activations land under `~/radiobox/activations/` (path configurable). Pull a sample after a week or so of real family use, eyeball the LLM-extracted queries, and decide whether to tighten `SPOTIFY_SCOPED_SYSTEM_PROMPT` or extend the fast-path regex to swallow more shapes.

## Why this isn't urgent

The fast-path regex catches the canonical "play X on spotify" shape. The LLM fallback only runs when ASR transcribed something the regex doesn't match — that's a small fraction of turns, and even when it misfires the user gets *something* (the search heuristic is forgiving). There's no observed regression in the wild; this is a "watch and iterate" item.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/spotify.rs` — `SPOTIFY_SCOPED_SYSTEM_PROMPT` constant + `extract_query_fast_path` regex.
- Activations buffer schema: `crates/radiobox-orchestrator/src/activations.rs` — `intent.args` is where extracted `query` lands.

## Pre-flight checklist if you pick this up

- [ ] Pull a week (or 100+ turns) of Spotify activations off the active host.
- [ ] Filter to LLM-fallback turns (Spotify-claimed + not regex-matchable).
- [ ] Tabulate (transcript, extracted_query) pairs; flag anomalies.
- [ ] If a clear pattern emerges: either widen the fast-path regex (preferred — bypasses LLM entirely) or add a few-shot anchor to the scoped prompt.
- [ ] Land a fixture in `level4_e2e.rs` for any phrasing that misfired, so the fix is tested.
