## ADDED Requirements

### Requirement: No-wake follow-up capture window

When the orchestrator's response to a dispatch indicates that a follow-up is expected (it carries an "expecting follow-up" signal and a follow-up deadline), the satellite SHALL re-arm a VAD-endpointed capture **without** running OpenWakeWord, bounded by that deadline. This is a distinct dispatch path through the wake loop, additive to the existing wake-initiated paths: it is entered only on an expecting-follow-up response and only until the deadline.

The satellite SHALL mirror the follow-up signal as local scalars (an `expecting_followup` flag and a `followup_deadline`) pushed down one-way from the orchestrator; it SHALL NOT decide on its own to open a follow-up window. A reply captured in this window SHALL be dispatched to `/listen` with `source=follow_up` and the originating turn's epoch, alongside the existing capture metadata. When the deadline passes with no captured speech, the satellite SHALL report a follow-up timeout and return to ordinary wake-listening.

A capture dispatched as `source=follow_up` SHALL NOT itself re-arm another follow-up window — the no-wake window is one hop only, so the open-mic path cannot chain.

#### Scenario: An expecting-follow-up response re-arms a no-wake capture

- **WHEN** a dispatch's response carries the expecting-follow-up signal and a deadline
- **THEN** the satellite opens a VAD-endpointed capture without running OpenWakeWord
- **AND** a captured reply is dispatched to `/listen` with `source=follow_up` and the originating epoch
- **AND** the existing capture metadata (`capture_ms`, `wake_confidence`, `wake_model`) is present and unchanged

#### Scenario: No reply before the deadline returns to wake-listening

- **WHEN** the follow-up window is open and the deadline passes with no captured speech
- **THEN** the satellite reports a follow-up timeout
- **AND** returns to ordinary wake-word-gated listening

#### Scenario: A follow-up dispatch does not chain another window

- **WHEN** a capture is dispatched as `source=follow_up`
- **THEN** the satellite does not re-arm a second no-wake window off that dispatch
- **AND** returns to ordinary wake-word-gated listening regardless of the response
