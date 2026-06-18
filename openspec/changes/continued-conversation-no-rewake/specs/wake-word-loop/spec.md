## ADDED Requirements

### Requirement: No-wake follow-up capture window

When the orchestrator's response to a dispatch indicates that a follow-up is expected (it carries an "expecting follow-up" signal and a follow-up window **duration**), the satellite SHALL re-arm a VAD-endpointed capture **without** running OpenWakeWord, bounded by the deadline it localizes from that duration. This is a distinct dispatch path through the wake loop, additive to the existing wake-initiated paths: it is entered only on an expecting-follow-up response and only until the deadline.

The satellite SHALL mirror the follow-up signal as local scalars (an `expecting_followup` flag and a `followup_window_ms` duration) pushed down one-way from the orchestrator, localizing its own deadline (`monotonic_now + window_ms`) so the two boxes need not share a clock; it SHALL NOT decide on its own to open a follow-up window. A reply captured in this window SHALL be dispatched to `/listen` with `source=follow_up` and the originating turn's epoch, alongside the existing capture metadata. When the deadline passes with no captured speech, the satellite SHALL report a follow-up timeout and return to ordinary wake-listening.

A capture dispatched as `source=follow_up` SHALL NOT itself re-arm another follow-up window — the no-wake window is one hop only, so the open-mic path cannot chain.

#### Scenario: An expecting-follow-up response re-arms a no-wake capture

- **WHEN** a dispatch's response carries the expecting-follow-up signal and a window duration
- **THEN** the satellite opens a VAD-endpointed capture without running OpenWakeWord
- **AND** a captured reply is dispatched to `/listen` with `source=follow_up` and the originating epoch
- **AND** the existing capture-metadata fields (`capture_ms`, `wake_model`) ride the request as on a wake turn; `wake_confidence` is carried as `0.0` because no wake word fired in this window (the `source=follow_up` field, not the confidence, marks the path)

#### Scenario: No reply before the deadline returns to wake-listening

- **WHEN** the follow-up window is open and the deadline passes with no captured speech
- **THEN** the satellite reports a follow-up timeout
- **AND** returns to ordinary wake-word-gated listening

#### Scenario: A follow-up dispatch does not chain another window

- **WHEN** a capture is dispatched as `source=follow_up`
- **THEN** the satellite does not re-arm a second no-wake window off that dispatch
- **AND** returns to ordinary wake-word-gated listening regardless of the response
