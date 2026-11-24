# A muttered "what is going on?" in a follow-up window was run as a command and answered with a 16 s weather forecast

Status: needs-triage
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session)
Related: `.scratch/archive/follow-up-window-real-command-discarded/01` (the 2026-09-21 decision this tests), `crates/radiobox-orchestrator/src/follow_up.rs` (`classify`, `decide_command_arm`)

## What happened (Pi, 2026-11-23, times UTC)

- 19:02:39, turn `69157c16`: said "volume seven", heard "play volume 7" (the ASR prompt
  bias, `.scratch/asr-initial-prompt-play-bias/01-volume-commands-heard-as-play.md`).
  Routed to BBC (classifier 0.9993); the scoped BBC intent found nothing; BBC spoke
  "I didn't find that BBC content. What would you like to play?" and opened a 10 s
  `repeat_that` follow-up window.
- 19:02:46, turn `9a60eb79` (`source=follow_up`, no wake word): heard "what is going on?".
  `follow_up_decider=unrelated` → `follow_up_action=run_command` → classifier picked
  `weather` at **0.76** → a forecast, `orch.tts.confirm` 16.0 s, turn 17.5 s. The listen
  watchdog fired during it.

## Why

By the 2026-09-21 decision an `unrelated` reply is not terminal: it falls through to
normal routing so that a real command the decider mislabelled still runs, and
`decide_command_arm` discards it only when the picker cannot place it. So the only
guard against cross-talk is the picker's ordinary 0.7 confidence threshold, the same
bar as for speech addressed with the wake word. Here the decider was right
(`unrelated`) and the picker let it through at 0.76.

## For triage

- A higher bar for a reply the decider itself called `unrelated` (a regex claim, or a
  classifier confidence well above 0.7)? Needs the confidences of the real commands
  the 09-21 fix was protecting.
- "what is going on" / "what's happening" as picker corpus rows for no-route.

## Comments
