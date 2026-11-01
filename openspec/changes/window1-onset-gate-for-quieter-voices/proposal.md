## Why

Maz's wife and the other women in the family say the box doesn't understand
them. In 11 of her wakes on 2026-11-01, 3 times the box decided she had gone
quiet while she was still saying "hey jarvis, what's the…". It then played the
late boop over her and heard nothing in the second window. Full findings are in
`.scratch/family-voice-recognition-gap/01` (Finding 4).

Window 1 latches speech only after 200 ms of consecutive sub-chunks at Silero
probability ≥ 0.5, inside the 500 ms no-speech window. Silero scores her
far-field voice at 0.2–0.6; Maz's scores 0.85+. An offline replay ran 1,036
prod clips through the real `vad_endpointed_capture`, with preroll priming.
It matches prod's bail decision on 95% of them.

| Window-1 bail rate | today (0.5 / 200 ms) | onset gate (0.35 / 128 ms) |
|---|---|---|
| real commands, voice <185 Hz (n=429) | 1% | 0% |
| real commands, voice ≥185 Hz (n=79) | **11%** | **5%** |
| no wake phrase (false wakes), <185 / ≥185 Hz | 60% / 66% | 55% / 53% |

Captures that ended ≥320 ms earlier than today's: 1 of 429 lower-voice
commands, 0 of 79 higher-voice ones. Two of her three cut-offs from
2026-11-01 replay as "keeps listening".

## What Changes

- New satellite knobs, window 1 only:
  - `RADIOBOX_WAKE_VAD_ONSET_THRESHOLD`, default 0.35;
  - `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`, default 128.
  They set the bar for the command's *start*. After speech latches, sub-chunks
  are judged against `RADIOBOX_WAKE_VAD_THRESHOLD` as before, so the
  end-of-speech tail is unchanged.
- The preroll-boundary relaxation (min-speech 0) still wins. When it applies,
  the shared threshold is used, as today.
- The tick-hold check ("dispatch rests only on the relaxed gate") compares
  against the onset min-speech, which is now window 1's normal bar.
- The after-boop second window and the follow-up window are unchanged.

## Risk

- **More false wakes reach the orchestrator.** About 5–13 points fewer false
  wakes bail in window 1. They are dispatched instead, and ASR plus the
  orchestrator's non-speech discard handle them. Most false wakes are now
  stopped earlier by the verifier.
- **Her voice is still near the tail threshold** (0.3–0.5 mid-word). An early
  endpoint mid-sentence is possible. The replay shows none, but it can't see
  past the 500 ms that bailed clips keep. Watch `wake.capture` `vad_speech_ms`
  and the turn audit.
- **Rollback.** Set `RADIOBOX_WAKE_VAD_ONSET_THRESHOLD=0.5` and
  `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS=200`, which is today's behaviour, or
  revert the commit.
