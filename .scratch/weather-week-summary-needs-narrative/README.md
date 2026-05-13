# Weather: week summary is too coarse — needs per-day or narrative shape

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (UTM manual validation)

## What

The current `Horizon::ThisWeek` summary collapses 5 days into one
sentence — highs, lows, and a binary "rainy / mostly dry" flag:

> "In Küsnacht this week, highs around 18, lows around 9, with rain
> on some days."

(That's the template fallback shape; Gemma's prose-composition
output is shaped by the same one-sentence system prompt.)

User feedback: this misses the part that matters. People want to
know **when** the rain is, **when** it brightens up. Something like:

> "Monday through Wednesday it's cold and rainy, then it brightens
> up Wednesday onward with highs of 18 by Friday."

## Why this matters

This is the only weather horizon where data shape really suffers
from one-sentence compression. Today and tomorrow are
naturally-one-sentence (single day). This-week needs more shape.

## Suggested approach

Two surfaces:

### 1. Update the Gemma prose system prompt for the multi-day case

The current prompt (in [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs)
`WEATHER_PROSE_SYSTEM`) says:

> Produce a single short spoken sentence (one or two clauses) ...

For the ThisWeek horizon, change the instruction:

> Produce a short spoken summary, one to three sentences, naming
> the days where conditions change meaningfully. Avoid listing every
> day individually unless conditions vary daily. ...

The orchestrator can choose the prompt based on `horizon`, or pass
the horizon as a structured input field and let the model adapt.

### 2. Update the deterministic template for ThisWeek

Today's template is in
[`template_summary`](../../../crates/radiobox-orchestrator/src/skills/weather.rs)
under the `_ =>` arm. Replace the "highs around X, lows around Y,
mostly dry/with rain on some days" with a per-day or change-point
narrative built from `Forecast.days[]`. A coarse rule: group
consecutive days with similar weather codes, name the transition
days.

The template is the LLM-failure fallback so it should still parse
the same JSON; the prose-vs-template gap shouldn't widen meaningfully.

## Acceptance (when promoted)

- "What's the weather like this week" produces a response that
  names at least one transition day when conditions change (e.g.
  "brightens up Wednesday onward"), or names the worst/best days
  when conditions are uniform.
- Today / Tomorrow horizons unchanged — already work well.
- Eval corpus still passes (utterances haven't changed; only
  response shape).

## Out of scope

- Hour-by-hour summaries (ROADMAP S5 *Does not ship*).
- Weather alerts / severe-weather highlights (separate ask).

## Related

- Weather skill: [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
- `template_summary` and `WEATHER_PROSE_SYSTEM` in
  [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs)
