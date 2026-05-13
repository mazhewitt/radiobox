# Weather: ad-hoc location override from voice ("weather in Flims")

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (UTM manual validation)

## What

Today `weather_query(horizon)` only takes a horizon — the location is
fixed to whatever's in `preferences.json` (currently Küsnacht by
default). The user wants:

> "What's the weather like in Flims"

to fetch the forecast for Flims, not Küsnacht.

## Why this matters

This is **not** "make the deployment roam". The household is still
fixed in Küsnacht (per
[`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)).
The user just wants one-shot queries about elsewhere — "is it sunny
in Lugano this weekend", "what's the weather at the cabin in Flims".
The default-location guarantee in design.md doesn't conflict; an
explicit-location query is a different request.

So: voice-readable per-query location is in scope; voice-writeable
default-location is still out (as resolved in design.md's open
questions).

## Suggested approach

### 1. Extend the Gemma tool schema

In [`radiobox-common::tool_schemas`](../../../crates/radiobox-common/src/tool_schemas.rs)
add an optional `location` field to `weather_query`:

```json
{
  "name": "weather_query",
  "parameters": {
    "properties": {
      "horizon": {"type": "string", "enum": ["today", "tomorrow", "this_week"]},
      "location": {
        "type": "string",
        "description": "Optional named location the user asked about
                        (e.g. 'Flims', 'Lugano'). Omit when the user
                        does not name a place — the orchestrator uses
                        the household default."
      },
      "heard_text": {"type": "string"}
    },
    "required": ["horizon", "heard_text"]
  }
}
```

### 2. Geocode location names

Use the same open-meteo geocoding API that resolved Küsnacht's
coordinates (`geocoding-api.open-meteo.com/v1/search?name=...&count=1`).
Cache results per session — most queries will repeat the same
locations. A small in-memory `Mutex<HashMap<String, (f64, f64, String)>>`
on `WeatherClient` (or a sibling type) is enough; persistence is not
required.

### 3. Update `dispatch_weather`

When the resolved command carries a `location`, geocode it before
calling `WeatherClient::fetch`. If geocoding fails (unknown place,
geocoding service unreachable), speak an error template:
`"I couldn't find <location>."` and fall through cleanly. If
geocoding succeeds, use the resolved coords + the original
human-readable name (so the prose says "in Flims" rather than the
canonical geocoder name).

### 4. Update the voice system prompt

In [`crates/radiobox-voice/src/lib.rs`](../../../crates/radiobox-voice/src/lib.rs)
the weather examples currently only cover horizons. Add per-location
examples:

- "what's the weather in Flims" → `weather_query(horizon='today', location='Flims')`
- "is it raining in Lugano tomorrow" → `weather_query(horizon='tomorrow', location='Lugano')`
- "what's the weather" → `weather_query(horizon='today')` (no location)

## Acceptance (when promoted)

- "What's the weather in <place>" returns a forecast for `<place>`,
  not the default.
- Place names should accept reasonable European cities; failure for
  unknown places speaks "I couldn't find <place>".
- Default-location queries unchanged.
- Eval corpus expanded: 2–3 named-location utterances (record WAVs
  for "weather in Lugano", "weather in Geneva tomorrow", etc.).

## Out of scope

- Persisting "set my default to Bern" via voice — explicitly rejected
  in design.md as a single-household installation.
- A location preferences alias list — geocoder lookup is fine for v1.

## Related

- Weather skill: [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
- Single-household design: [`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)
- Geocoding API used to verify Küsnacht coords: `https://geocoding-api.open-meteo.com/v1/search`
