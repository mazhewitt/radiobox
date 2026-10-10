# Bug: an invented transcript from a ~1.3 s capture started Spotify over a BBC programme

Status: needs-triage
Priority: medium
Reported: 2026-10-10
Reporter: Claude (found while tracing the FOOC resume incident; see README)
Turn: `4d710091-adc5-4983-aa85-6b6d3523c40e`

## Symptom

FOOC had just resumed (16:31:22). At 16:31:53 a wake fired (hey_jarvis
0.989), the capture was 41 004 bytes (~1.3 s), and Whisper (medium.en,
Studio) returned:

> the weeknd, placebo, blur, daily mix, the weeknd, placebo, blur, daily mix, the weeknd,

That reads like a Spotify home-screen tile list: repeated and comma-chained,
a classic Whisper loop from near-silence. The classifier picked
`llm_fallthrough` (0.968). The LLM played the Spotify playlist "ALL SONGS BY
THE WEEKND", which **replaced the BBC programme**. Maz said "stop" 40 s later.

Wake clip: `wake-clips/date=2026-10-10/20261010T163154Z_4d710091-adc5-4983-aa85-6b6d3523c40e_c0.9885.wav`
on aduki-nas. Listen to it first: was a real command spoken, or was it a false
wake?

## Related

- `voice-turn-mixup/02`: the non-speech annotation guard (`(beep)`). This is
  the same class: an ASR artefact routed as a real command. That guard catches
  bracketed annotations, not repetition loops.
- `wake-false-activation-reduction/`, if the clip turns out to be a false wake.

## Open questions

- Is a cheap invented-transcript guard worth adding? For example, refuse a
  transcript whose word count is implausible for the capture's speech duration
  (`vad_speech_ms`), or one with a repeated n-gram loop. Where should it live:
  next to the `non_speech` guard?
- Should a content-replacing play from an `llm_fallthrough` route need higher
  confidence while another provider is actively playing?
