# BBC scoped dispatch prefers `play_live_radio` over `play_audio` when a programme name contains a station name

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (surfaced by claude during S3.6 corpus_routing_matrix_s36)

## What

Failed utterance from the S3.6 matrix:

- Transcript: `Play Six Music album`
- Expected: `play_audio(name="Six Music album")`
- Actual: `play_live_radio(station="Six Music")`
- Route: `picker_routed` → `bbc` → BBC scoped LLM call
- Latency: 6.6 s

The scoped LLM (`gemma4:e4b`, BBC scoped prompt + `bbc_tools()` only) saw "Six Music" inside the phrase and went for the live-station tool, even though "Six Music album" is a programme-shaped phrase that should land in `play_audio`. The aggregator path (Arm A baseline) handled the same utterance correctly — different prompt context.

## Impact

This is the single regression that knocked Arm C below Arm B in the matrix and forced the bisection ship-subset decision. With BBC out of the picker, the live-station regex still claims "Play Radio 4" etc.; everything else falls through to the aggregator, which gets this case right today. The scoped-dispatch code for BBC stays in tree but is unreachable from the picker.

## Plausible fixes (not yet attempted)

1. Add a few-shot anchor to `BBC_SCOPED_SYSTEM_PROMPT` of the shape "play Six Music album → play_audio(name='Six Music album')" — explicit "X album" / "X podcast" / "X programme" disambiguation. Risk: may overfit and break the "play Six Music" station case if added carelessly.
2. Widen BBC's claim regex to recognise "play <station> <suffix>" where the suffix is "album", "podcast", "programme", "show" and route to `play_audio` directly. Avoids the LLM call entirely for this class.
3. Rerun the matrix on a fresh corpus with more "<station-name> album/podcast" phrasings to see if this is one-off or systematic.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/bbc.rs` — `BBC_SCOPED_SYSTEM_PROMPT` and `BbcSkill::dispatch`.
- `openspec/changes/scoped-dispatch-bbc-timer-shopping/eval-matrix.md` — full Arm C and B+bbc tables show this is the only divergence vs Arm B.
- `design/ROADMAP.md` — S3.6 entry calls out this failure as the reason BBC is out of the post-S3.6 picker-advertised set.

## Why this isn't urgent

The matrix shipped a subset that holds at the Arm B accuracy (67/68). BBC's claim path is unchanged. The only behaviour difference vs an Arm C ship is that open-vocab BBC paraphrases (e.g. "could you put on something funny") now take the aggregator path instead of a scoped one — slightly slower, same accuracy. The fix here is "make BBC scoped winnable on a future matrix" rather than "unblock a regression in prod."
