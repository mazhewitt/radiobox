# Bug: an invented transcript from a ~1.3 s capture started Spotify over a BBC programme

Status: ready-for-agent (refined 2026-11-11, Maz — **invented-transcript guard: repetition loop + words-per-second, both; a trip takes the existing non-speech short-circuit; the 'higher confidence while playing' question is parked**; see "## Refined 2026-11-11" at the bottom) — was: needs-triage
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

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **Add an invented-transcript guard with both checks:** a repeated-phrase loop and a
  words-per-second ceiling.
- **A trip takes the same path as `(beep)`:** the existing non-speech short-circuit
  (`short_circuit_empty_turn`), under its own marker.
- **Parked:** "should a content-replacing `llm_fallthrough` play need higher confidence while
  another provider is playing". Revisit only if a hallucination gets past this guard.
- Listening to the wake clip is not needed for this fix (the transcript is garbage either way).

### Facts checked 2026-11-11

- The existing guard: `crates/radiobox-orchestrator/src/non_speech.rs` (`scrub` →
  `Scrubbed::Kept | Empty`), wrapped by `decide_non_speech` in `http/listen/turn_decision.rs:63`
  and called at `http/listen/mod.rs:392`, after wake-strip and before routing.
- What a short-circuit does today (`short_circuit_empty_turn`, `http/listen/mod.rs` ~74–130):
  plays the late boop, ends the listen (state-aware, so ducked playback resumes), and records
  the turn under a marker. **It re-prompts (opens the after-boop capture window) only for
  `STRIPPED_EMPTY` on a wake turn** (`should_reprompt`, `turn_decision.rs`), not for
  `non_speech_discarded`. So a guard trip = one boop, the programme carries on, no second listen.
- The orchestrator has the WAV bytes (`wav_bytes = bytes.len()`, `mod.rs:279`), so the capture's
  true duration is known exactly (16 kHz mono 16-bit: bytes / 32 000 s, minus the WAV header).
  The incident capture was 41 004 bytes ≈ 1.28 s for 15 words ≈ 11.7 words/s.

### Scope (one unit)

1. **Pure detector** beside `scrub`, in `non_speech.rs` (or a sibling module if that file's job
   gets muddy, say why): `fn looks_invented(text: &str, audio_ms: u32) -> Option<Reason>` with
   - **Loop:** any run of **≥ 3 normalised tokens** (lowercase, punctuation stripped) that occurs
     **≥ 2 times** → `Reason::RepetitionLoop`. Two-token repeats ("new york, new york") must not trip.
   - **Rate:** `words / (audio_ms / 1000) > 6.0` → `Reason::TooManyWordsForAudio`. Count words on
     the **stripped** transcript but divide by the **whole** capture, so the wake phrase in the
     preroll only makes the check more lenient. Skip the rate check when the duration is unknown
     or under ~300 ms (avoid divide-by-tiny).
   - Both thresholds are named constants with a comment citing this incident; no env knobs unless
     a test needs one.
2. **Wire it** into `decide_non_speech` (or the step right after it): a trip returns
   `ShortCircuit` with a **new marker** `invented_transcript_discarded` (countable separately from
   `non_speech_discarded`), logs `asr.invented_transcript_discarded reason=<loop|rate>
   raw_transcript=...` at INFO, and sets a span attr with the reason. `should_reprompt` stays false
   for it (same as `(beep)`).
3. **Tests:**
   - Unit (detector): the incident transcript at 1 280 ms → loop (and rate); a long, real
     transcript at normal speed → none; "play new york, new york" → none; a legitimately long
     command at ~3 words/s → none; 7 words in 1 s → rate; unknown duration → only the loop check.
   - Turn level (the existing `http_listen` contract-test surface): the incident transcript with
     an ~41 KB WAV short-circuits with the new marker, plays the boop, dispatches no skill, and
     resumes the ducked BBC playback. Use the `contracts/` fixtures for any resolver body.
   - Mutation-check: removing either check reds its own test.
4. **Corpus sanity:** run the detector over the transcripts in `sounds/manifest.toml` and the
   routing corpora the orchestrator tests already load; **zero** real rows may trip. If any does,
   stop and report the row instead of loosening silently.

### Human check after the Pi deploy

- Loki: count `invented_transcript_discarded` for a week; read every hit's `raw_transcript`. A
  real command among them means a threshold is wrong.
