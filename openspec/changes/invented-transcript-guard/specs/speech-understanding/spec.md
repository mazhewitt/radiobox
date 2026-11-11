## MODIFIED Requirements

### Requirement: Empty post-strip transcript triggers a late-boop and short-circuits the pipeline

When a `/listen` request has `source=wakeword` and the post-strip transcript is empty or whitespace-only (e.g. the captured WAV contained only the wake phrase, perhaps because the wake-phrase tail bled past capture-open and caused VAD to extend capture), the orchestrator SHALL short-circuit the voice pipeline — EXCEPT when the raw (pre-strip) transcript matches the closed courtesy set (see "Courtesy phrases are terminal non-command turns" and the courtesy-precedence scenario under "Wake-phrase strip before LLM invocation"), in which case the turn ends as a silent courtesy turn and none of the following applies. Otherwise it SHALL:

- POST `/play-canned/boop` to the satellite (fire-and-forget) so the user hears the late-boop "still listening?" cue.
- SHALL NOT invoke the LLM.
- SHALL NOT trigger the post-capture canned ack (`right_you_are` etc.) — that cue confirms a real command was understood, which did not happen here.
- SHALL NOT trigger the implicit unpause defined in `audio-duck-on-wake` (the user gave no command; treat this like a no-speech bail at the satellite layer). The orchestrator MAY still resume playback via the same `/unpause` mechanism — but only if the wake-driven duck paused playback — so that audio comes back. Implementations SHALL preserve user-perceived parity with the satellite-side no-speech bail.
- SHALL NOT end the turn at the boop. That cue means "go ahead, I'm listening" everywhere else in the system, so the orchestrator SHALL hold the listen window (and with it the duck) open and SHALL signal the satellite to open its after-boop capture window — the same window the satellite opens when it plays the boop itself (capability `wake-word-loop`). The end-of-listen, and therefore the resume above, is deferred to whichever ends that window: the command it captures, its `/listening/cancel` on a silent timeout, or the listen watchdog. A cue that invites the user to speak while nothing is listening is worse than the acoustic ambiguity that produced it (prod turn `b4e891f9`, `.scratch/boop-then-nothing-listens/01`).
- SHALL return a `200 OK` `/listen` response with a body indicating no command was resolved and that a re-prompt is expected (e.g. `{"ok": true, "stripped_empty": true, "expecting_reprompt": true}`); the response SHALL NOT be a 4xx/5xx error.
- SHALL log a `wake.stripped_empty` diagnostic at INFO including the raw transcript, and record `reprompt=true` on the receive span.

The re-prompt SHALL be limited to `source=wakeword`. A `source=follow_up` capture that strips to empty SHALL end the turn at the boop as before — the no-wake window is one hop and must never chain — and a transcript that is only a non-speech annotation (the `(beep)` discard) SHALL likewise end the turn, since that transcript is typically the box hearing its OWN boop and re-prompting would loop.

A transcript that survives the strip and the non-speech discard but is INVENTED by the ASR SHALL take the same short-circuit and likewise end the turn without a re-prompt (so ducked playback resumes). A transcript is invented when, after lowercasing and stripping punctuation, a run of 3 or more tokens occurs at least twice without overlap (a repetition loop; a two-token repeat such as "new york, new york" is not one), or when its word count divided by the duration of the whole received audio exceeds 6.0 words per second. That duration SHALL be measured from the received WAV itself (its `data` length over its byte rate), NOT from the `capture_ms` form field, which carries the satellite's configured capture cap rather than the captured length. The rate check SHALL be skipped when the body does not parse as WAV or its audio is shorter than 300 ms. The orchestrator SHALL log `asr.invented_transcript_discarded` at INFO with the reason (`loop` or `rate`) and the raw transcript, and SHALL record `invented_transcript_discarded=true` and `invented_reason` on the receive span (prod 2026-11-11, `.scratch/bbc-resume-after-pause/04`: a ~1.3 s capture transcribed as a looping tile list started Spotify over a BBC programme).

#### Scenario: Captured wake-phrase-only WAV short-circuits to late-boop

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis" (capture caught the wake-phrase tail and nothing else)
- **AND** the wake-phrase strip reduces the transcript to an empty string
- **THEN** the orchestrator POSTs to the satellite's `/play-canned/boop`
- **AND** does NOT invoke the LLM
- **AND** does NOT POST a post-capture canned ack
- **AND** returns `200 OK` with `stripped_empty: true` AND `expecting_reprompt: true` in the body
- **AND** holds the listen window open rather than completing it, so the satellite's after-boop window captures the command the user speaks next and the duck is restored when THAT window ends
- **AND** logs `wake.stripped_empty` at INFO

#### Scenario: Whitespace-only post-strip transcript is treated as empty

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis." (trailing punctuation included in the strip regex's tail)
- **AND** the strip yields a transcript containing only whitespace
- **THEN** the orchestrator applies the same short-circuit as for an empty transcript

#### Scenario: Non-empty post-strip transcript proceeds normally

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis play radio 4"
- **AND** the strip yields "play radio 4"
- **THEN** the orchestrator does NOT POST to `/play-canned/boop`
- **AND** invokes the LLM with the stripped transcript as defined in "Wake-phrase strip before LLM invocation"

#### Scenario: A courtesy sign-off that strips to empty is not short-circuited

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "Thank you, jarvis." (empty after the wake-only-utterance pass)
- **THEN** no boop is played, the listen window is not held open and the response does not carry `expecting_reprompt`
- **AND** the turn ends as a courtesy turn (`outcome=courtesy` on `orch.recv`)

#### Scenario: A looping transcript is discarded as invented

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "the weeknd, placebo, blur, daily mix, the weeknd, placebo, blur, daily mix, the weeknd,"
- **THEN** the late-boop is played, no skill or LLM is invoked and the response is the `stripped_empty` shape without `expecting_reprompt`
- **AND** the listen window is ended and `invented_transcript_discarded=true`, `invented_reason=loop` are recorded on the receive span

#### Scenario: A transcript too fast for its capture is discarded as invented

- **WHEN** a `/listen` request arrives with `source=wakeword`, `capture_ms=4000` and a WAV holding 1.0 s of audio
- **AND** the ASR transcript has 12 words with no repeated run
- **THEN** the turn short-circuits exactly as for a looping transcript, with `invented_reason=rate`
- **AND** the same transcript with a WAV holding 4.0 s of audio is routed normally
- **AND** the same transcript with a body that does not parse as WAV is routed normally (rate check skipped)
