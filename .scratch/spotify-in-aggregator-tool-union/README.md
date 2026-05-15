# Add play_spotify to the LLM aggregator's tool union (safety net for ASR-degraded turns)

Status: ready-for-agent
Reported: 2026-05-15
Reporter: mazda (parked as 13.4 at the close of `openspec/changes/add-spotify-playback`)

## What

Per memory `feedback_add_play_spotify_to_aggregator` and `feedback_picker_as_overlay_not_replacement`:

When ASR times out or fails (`RADIOBOX_ASR_FALLBACK=gemma_audio`), the audio bypasses the transcript-based skill router and goes directly to the aggregator. The aggregator runs `gemma4:e4b` with the union of every advertised skill's tools.

`play_spotify` is deliberately NOT in the aggregator's tool list today — Spotify is a regex-claim-only skill, scoped to the transcript pathway. The consequence, observed in UTM voice testing 2026-05-15:

- User says: "play blur on spotify"
- ASR times out → audio falls through to `gemma_audio`
- Aggregator has `play_audio` but not `play_spotify`
- gemma hallucinates `play_audio(name="blur")` — a BBC tool call for a clearly-Spotify utterance
- Resolver searches BBC Sounds, finds nothing, fails

The regex-claim primary path stays as-is (no change to claim semantics). What changes is the aggregator's safety net for ASR-degraded turns — it should be able to dispatch Spotify too.

## What to do

Per the skill-routing spec's "picker as overlay, not replacement" rule (memory: `feedback_picker_as_overlay_not_replacement`), the aggregator must include every tool that could legitimately handle an audio-only turn. `play_spotify` qualifies.

Required edits:

1. **`SpotifySkill::tool_subset()`** — return the `play_spotify` schema (currently returns `vec![]` per the picker-only design).
2. **`SpotifySkill::system_prompt_fragment()`** — return a short prompt fragment instructing the aggregator on when to pick `play_spotify` over `play_audio` (i.e. when the utterance mentions Spotify, album, track, artist, playlist, or any Spotify-specific surface). Keep it terse; the aggregator's prompt is already long.
3. **`default_intent_tools`** (or wherever the aggregator's tool union is assembled) — include `play_spotify`.
4. **`tools::tool_call_to_command`** — teach the aggregator-side mapper to convert `play_spotify { query }` tool calls into the same command shape the skill router produces, so the post-aggregator dispatch handler treats them identically.
5. **Skill-routing spec assertion** — the spec currently asserts `play_spotify` is NOT in the aggregator. Invert this assertion.
6. **Test** — add a `level4_e2e.rs` case (or a new offline spec) where audio-only "play blur on spotify" routes through the aggregator and produces `play_spotify(query="blur")`. The corresponding hallucinated-`play_audio` case should still be a failure mode caught by the test, so we know if we regress.

## Why this isn't done already

The S4 ship's principle was "Spotify is a regex-claim skill, not picker-routed" — and the aggregator-exclusion was a corollary. The ASR-degraded case wasn't considered until UTM testing surfaced it. Per `feedback_picker_as_overlay_not_replacement`, the picker overlay is allowed to be selective but the aggregator safety net must stay complete.

## Why it's still safe to skip the picker

Adding `play_spotify` to the aggregator does NOT add it to the picker. The picker stays selective; the aggregator is the catch-all. The regex claim remains the primary path for transcript-based turns. This is purely about the audio-only path.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/spotify.rs` — `SpotifySkill::tool_subset`, `system_prompt_fragment`.
- `crates/radiobox-orchestrator/src/tools.rs` (or wherever `tool_call_to_command` lives) — aggregator tool-call mapper.
- `crates/radiobox-orchestrator/src/server.rs` or `intent/mod.rs` — wherever `default_intent_tools` assembles the aggregator's tool union.
- `openspec/specs/skill-routing/spec.md` (or the active change) — the assertion to invert.
- `crates/radiobox-orchestrator/tests/level4_e2e.rs` — add the audio-only Spotify case.

## Related memories

- `feedback_add_play_spotify_to_aggregator` — the directive.
- `feedback_picker_as_overlay_not_replacement` — the underlying principle.
- `project_spotify_disambiguation` — why regex-claim primary path stays the way it is.
