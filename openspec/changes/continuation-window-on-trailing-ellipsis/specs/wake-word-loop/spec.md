## ADDED Requirements

### Requirement: A follow-up window armed without a spoken prompt is cued by the boop

A continuation window SHALL be signalled with the existing `expecting_followup` / `followup_window_ms` fields and no `tts`, so the `/listen` envelope is unchanged. When the satellite arms a clarification-kind follow-up window from a response that carries no `tts`, it SHALL play the listening boop before the window's first capture, sequenced as the after-boop second window is: the warm-up gate wait, the boop, then the ~250 ms drain (`SECOND_WINDOW_DRAIN_MS`) so the tone does not pollute the capture. A window armed after a spoken prompt plays no cue and no drain, as today. The reply is dispatched `source=follow_up`. The window-1 end-of-speech tail (`RADIOBOX_WAKE_VAD_TAIL_MS`, 300 ms) is unchanged.

#### Scenario: A tts-less follow-up arm boops, drains, then captures

- **WHEN** `/listen` returns `expecting_followup` with a `followup_window_ms` and no `tts`
- **THEN** the satellite plays the boop, waits the drain, and then opens its follow-up capture
- **AND** the next capture is dispatched `source=follow_up`

#### Scenario: A follow-up arm after a spoken prompt plays no cue

- **WHEN** `/listen` returns `expecting_followup` with a `tts` diagnostic (the clarifying prompt was spoken)
- **THEN** the satellite opens its follow-up capture with no boop and no drain
