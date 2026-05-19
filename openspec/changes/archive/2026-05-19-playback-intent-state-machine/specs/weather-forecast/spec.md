## MODIFIED Requirements

### Requirement: Weather responses use the existing confirmation dispatch seam

The weather skill SHALL deliver its spoken response by calling `dispatch_confirmation` directly with the rendered prose (Gemma-composed or template). The returned `SkillOutcome` SHALL set `confirmation: None` so the router does not double-speak.

Resume policy after the weather response SHALL be governed by the orchestrator's `PlaybackIntent` state machine (see `audio-duck-on-wake`): when `/listening/start` ducked a previously-playing provider, end-of-listen resumes via the provider-appropriate API; when the state is `UserStopped` (the user said "stop" earlier), no resume fires. The weather skill itself does not carry a per-skill `should_unpause_after` flag — that field was removed by the `playback-intent-state-machine` change.

Because weather responses are variable-length prose, no canned-WAV short-circuit applies — every weather response renders through Piper TTS. This SHALL NOT require any change to the spoken-response capability; weather is handled by the existing Piper-fallback branch.

#### Scenario: Skill speaks via dispatch_confirmation and returns confirmation: None

- **WHEN** the weather skill produces prose (Gemma-composed or template)
- **THEN** it calls `dispatch_confirmation` with the prose
- **AND** the returned `SkillOutcome.confirmation` is `None`
- **AND** the router does not invoke a second TTS render

#### Scenario: Radio resumes after the weather response when playback was ducked

- **WHEN** `/listening/start` ducked a previously-playing provider before the weather turn
- **AND** the weather skill returns a `SkillOutcome` after speaking
- **THEN** the orchestrator's end-of-listen path resumes playback via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`

#### Scenario: Radio stays stopped after the weather response when user previously stopped

- **WHEN** the user said "Jarvis, stop" on a prior turn (`PlaybackIntent == UserStopped`)
- **AND** the user then asks "what's the weather"
- **THEN** end-of-listen sees `UserStopped` and does NOT resume
- **AND** audio remains stopped after the weather TTS finishes
