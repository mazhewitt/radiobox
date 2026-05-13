# Weather: speak a "fetching the weather" interstitial to mask latency

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (UTM manual validation)

## What

End-to-end weather latency on UTM is ~15 seconds:

- 8s — Gemma tool selection (audio → `weather_query(today)`)
- ~1s — open-meteo fetch
- ~5s — Gemma prose composition (native `/api/chat` with `think:false`)
- ~1s — Piper render + Pi audio buffer

15s of silence between wake-word ack and the forecast is too long. The
user can't tell whether the system heard them, is thinking, or
crashed.

## Why this matters

This was [design.md's "Open Question" #2](../../openspec/changes/2026-05-13-weather-skill/design.md):

> Should weather have a hot-key shortcut in the canned-ack manifest
> for "preparing your forecast..." as immediate audible feedback?
> **Open — wait for measured per-turn latency on the Pi.**

The measurement is in: 15s is real. Time to fire the interstitial.

## Design notes

Post-pivot, weather is LLM-routed (not regex). The interstitial can't
fire "at the moment the regex match fires" as the design hinted —
there's no regex. Three plausible trigger points:

1. **After Gemma tool selection lands**, before open-meteo fetch.
   ~8s into the turn — already late.
2. **At the start of every `/listen` turn**, generically.
   Too eager — non-weather turns shouldn't say "fetching the weather".
3. **Inside `dispatch_weather`, before `WeatherClient::fetch`**.
   The natural seam. After Gemma routed but before the next 6s of
   work. Saves 6s of perceived silence.

Option 3 is the cleanest. The interstitial would be a canned WAV
(short — "Let me check…" / "One moment for the weather…") dispatched
via the satellite POST /play-canned/<id> seam that
`[project_followup_canned_confirm_shortcircuit](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_canned_confirm_shortcircuit.md)`
introduced. Then the real prose arrives 6s later via dispatch_confirmation
and replaces nothing — interstitials don't need to be cancelled,
they're acknowledgement noise.

## Acceptance (when promoted)

- A canned WAV ("let me check the weather" or similar) plays within
  ~1s of `dispatch_weather` being invoked.
- The full forecast prose plays as before, ~6s later.
- No regression on text-only (`/say`) path — interstitial only fires
  when the channel is audio (wakeword-driven).
- Eval corpus unaffected (the corpus runs `intent()` only, doesn't
  exercise `dispatch_weather`).

## Related

- Weather skill: [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
- Canned-confirm shortcut infra: [`project_followup_canned_confirm_shortcircuit`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_canned_confirm_shortcircuit.md)
- Streaming TTS is the heavier-lift alternative; was a design.md
  non-goal for v1 and stays that way.
