# "Hey Jarvis, resume" misheard as "the job is resumed" / "it was you": resume silently lost

Status: needs-triage
Priority: medium (third sighting; the user gets silence or a teaching reply instead of their programme)
Reported: 2026-10-27
Reporter: Claude (14-day Pi log review with Maz)

## Sightings (Pi, UTC; ground truth = whisper-large on the NAS wake clip)

| When | Said | Prod ASR (whisper.cpp medium.en) | Outcome |
|---|---|---|---|
| 2026-10-10 16:29:47 | (resume, see README) | "the job is resumed" | weather, teaching reply |
| 2026-10-18 14:57:48 | "Okay Jarvis, resume." | "it was you." | aggregator fallthrough, teaching reply |
| 2026-10-27 18:11:59 | "Hey Jarvis, resume" (clip: "HR was resumed.") | "the job is resumed." | classifier → `weather` @ 0.80, scoped intent `ok:false`, silent |

Turn `adb5df76-d945-4e19-a107-9ee4596259c4` (10-27): Radio 4 had been stopped
10 min earlier (18:01 "stop playing").

## Two failures stacked

1. ASR: "Jarvis, resume" is a short utterance where "Jarvis" isn't recognised,
   so wake-strip leaves "the job is" in place (`stripped=false`).
2. Routing: the picker classifier sends "the job is resumed." to `weather` at
   0.80 — the same "weather as a sink for garbled text" pattern as
   `corpus-replay-per-quant-ci-gating` (help questions → weather @ 0.94). A
   transcript containing "resume(d)" with paused/stopped playback is a strong
   playback-control signal that a regex pre-claim could take
   (deterministic pre-claims are the established fix for ASR-shape drift).

## Questions for triage

- Pre-claim `\bresum(e|ed|ing)\b` → playback-control resume when something is
  paused/stopped within N minutes? Risk: false wakes during speech containing
  "resume".
- Add classifier corpus rows ("the job is resumed" → playback-control) so the
  weather sink weakens?
