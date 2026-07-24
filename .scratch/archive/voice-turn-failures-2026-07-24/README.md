# Voice-turn failure audit — 2026-07-24 (the frustrating day)

Status: archived 2026-07-24 — split into `.scratch/voice-reliability/` (issues 01–06 map to clusters F1–F10 below); kept for the turn-id evidence and per-failure detail

Method: pulled all 30 wake clips for the day from the NAS corpus
(`/volume1/docker/radiobox-logs/wake-clips/date=2026-07-24/`), re-decoded each
with whisper **large-v3** (mlx) as ground truth, then joined every `turn_id`
against Loki (orchestrator + wakeword + resolver) to see what the box actually
heard (prod ASR = whisper.cpp **small.en**) and did.

Caveat: clips only hold preroll + the first capture window (~1.2s), so for
turns where VAD bailed and re-captured after the boop, the clip shows the wake
phrase and the command text comes from the prod ASR log line.

## Day in numbers

- 30 wake events → 24 real command turns, 6 non-commands (false wakes /
  "thank you" courtesies: `4472e635`, `a25df7b3`, `98ded363`, `0943d282`,
  `613149f3`, `7b0e8e83`).
- Of 24 real commands: **14 succeeded, 10 failed** — a ~42% failure rate.
- Successes: play radio 4 (×2), stop (×3), pause, rewind 70 min, play PM on
  Radio 4, fast forward 25 min (3rd attempt), louder, volume up, quieter,
  play Charli XCX track (2nd attempt), resume-adjacent none.

## The failures

### F1 — `911ce25a` 17:56:46 — "Jarvis, resume" ignored (VAD no-speech bail)

Whisper-large hears speech in the clip (garbled "this regime" ≈ "Jarvis
resume"); satellite spans show `vad_endpointed=false, vad_speech_ms=0,
vad_no_speech_bailed=true` in BOTH `wake.capture` and `wake.capture_after_boop`.
No ASR, no action, user got a boop and silence.

### F2 — `a647afb8` 17:56:53 — retry: ASR ate the wake word → `unknown_entity` error

Prod ASR: `raw_transcript="my job is resume."` → wake-strip produced
`"is resume."` → aggregator → `/play` with `outcome=unknown_entity`,
`ok=false`, spoken error (`orch.tts.error`). small.en mangling "Jarvis" into
"my job is" defeats both the strip and the intent.

### F3 — `8371d0e1` 17:57:01 — retry #2: "resume playing" answered as **now-playing**

ASR: `"my job is resume playing."` → stripped `"is resume playing."` →
aggregator routed skill=`now-playing`. Box announced what's playing instead of
resuming. User gave up on resume entirely (next turn asks for PM afresh).
Three attempts, zero resumes.

### F4 — `4daae538` 17:58:04 — "forward … 25 minutes" started a **25-minute timer**

ASR: `"forward wine, 25 minutes."` (user asking to skip forward in PM).
Picker classifier picked `timer` with confidence **0.9997**; Gemma salvage
produced `start_timer(duration_secs=1500, heard_text='forward wine, 25
minutes.')`. A phantom timer was armed. See F8 for the blast radius.

### F5 — `9b6bf646` 17:58:17 — retry: timer intent error spoken

ASR: `"ford wine, 20 minutes."` → picker again `timer` (0.9997) →
`voice.intent ok=false` → `outcome=no_speech` + `orch.tts.error`. Second
consecutive seek attempt turned into a spoken timer error. (Third attempt
17:58:31 "fast forward 25 minutes" finally hit playback-control →
`seek_relative` → resolver `/seek` — success.)

### F6 — `9ab74a74` 17:59:38 — "play <track> on Spotify" → `unknown_entity` error

ASR matched whisper-large ("play music fashion film on spotify") but the
spotify skill returned `outcome=unknown_entity`, `ok=false`, spoken error
(9.3s turn). The 18:18 rephrase "playing music fashion film by charli xcx"
(`cdbef4f0`) succeeded via aggregator, so the entity was resolvable — first
attempt's scoped extraction/search failed.

### F7 — `0b15e7a1` 18:06:03 — "increase volume" misrouted to **bbc** skill

ASR: `"great jarvis, increased volume."` (wake word not stripped —
`stripped=false`). Picker classifier confidently picked `bbc`; scoped bbc
intent `ok=false`; follow-up capture heard "hey, jarvis." → wake-phrase-only
late-boop. Volume never changed until the user re-woke and said "louder"
(`edf8a90e`, regex-claimed, worked). Same family as the fixed
followup-wake-prefix bug in `.scratch/voice-turn-mixup/` but on the *first*
utterance: "great jarvis," prefix survives the strip and poisons routing.

### F8 — `0b112f9a` 18:23:24 — "Jarvis, stop" (the phantom timer chime) ignored

The F4 timer fired at 18:23:12 (`timer fired; firing chime …
duration_secs=1500`). Twelve seconds later the user said "Jarvis stop" —
clearly audible in the clip (whisper-large: "Jarvis stop") — but VAD bailed
in both capture windows (`vad_speech_ms=0`), no ASR, no action. User was left
with a chiming box that they never asked for and couldn't voice-stop.
Compound failure: F4 armed it, VAD-miss kept it ringing.

### F9 — `4acf1229` 18:35:34 — likely "stop playing" attempt ignored (VAD bail ×2)

Clip whisper: "service." (garbled). Both capture windows bailed no-speech.
Sandwiched between "quiet, quieter" (18:35:22, worked) and a successful
"stop playing" (18:35:45), so almost certainly a missed command. Same
signature as F1/F8.

### F10 — `46b8ec0c` 20:42:41 — "play Spotify" → validation error

ASR: `"play spotify."` → spotify skill claimed it → `outcome=validation`,
`ok=false`, spoken error. "Resume/just play Spotify" with no entity is a
reasonable ask; the skill rejects it instead of resuming the session or
asking what to play.

## Clusters (for triage)

1. **VAD no-speech bail eats short commands** — F1, F8, F9 (3 of 10, and F8
   is the worst UX of the day). Short imperatives ("stop", "resume") spoken
   promptly after "Jarvis" get `vad_speech_ms=0` in both windows. Needs a
   look at satellite VAD thresholds/window timing; the clips exist as repro
   audio and whisper-large hears the words fine.
2. **small.en mangles the wake word into content** — F2, F3, F7 ("my job
   is…", "great jarvis…" surviving the strip and poisoning the
   classifier/aggregator). Wake-strip is too literal; consider fuzzy
   wake-prefix stripping before routing (extend the 69522a4 approach to
   first utterances and ASR variants).
3. **Picker classifier overconfident on garbled text** — F4/F5 (timer @
   0.9997 on a seek), F7 (bbc on a volume command). The confidence gate is
   not protective when ASR text is off-distribution. F4's `start_timer`
   prose-salvage also shows scoped Gemma will happily invent a timer from a
   seek utterance.
4. **Spotify skill entity/validation gaps** — F6, F10. `unknown_entity` on a
   resolvable track, `validation` on bare "play spotify".

Turn IDs above replay in Loki with `{job="systemd-journal"} |= "<turn_id>"`.
Whisper-large transcripts for all 30 clips:
scratchpad `clips-2026-07-24/transcripts.json` (session-local; clips
themselves stay on the NAS per the corpus privacy posture).
