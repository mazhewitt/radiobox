## MODIFIED Requirements

### Requirement: Playback integration via existing orchestrator

Resolved commands SHALL be executed by the existing orchestrator machinery in `radiobox-orchestrator`; the speech-understanding layer MUST NOT duplicate tier selection, resolver calls, playback invocation, or TTS invocation. The laptop CLI invokes the speech pipeline by uploading WAV audio to `/listen` or text to `/say` on the orchestrator. The orchestrator runs voice → tool-call → optional spoken response → resolver-owned playback/control/search. Playback is delegated to the resolver's `/play`, `/pause`, `/stop`, and `/state` endpoints; `RADIOBOX_PLAYBACK_TARGET` is not part of the contract.

#### Scenario: Audio utterance drives BBC Sounds playback

- **WHEN** the user runs `radiobox listen <wav>` on the laptop where the audio says "play Radio 4"
- **AND** the laptop CLI is configured with `RADIOBOX_ORCHESTRATOR_URL` pointing at a running orchestrator container
- **AND** resolver and Ollama are both reachable from the orchestrator
- **THEN** the laptop CLI uploads the WAV to `POST /listen` on the orchestrator
- **AND** the orchestrator's existing voice → tool-call → resolver playback path runs server-side
- **AND** BBC Radio 4 audio plays through the resolver-owned mpv path on the VM/Pi audio sink when audio hardware is available
- **AND** the response includes `tool: "play_live_radio"`, the resolved canonical station ID, and the resolver playback state

#### Scenario: Text utterance drives the same pipeline over /say

- **WHEN** the user runs `radiobox say "play Radio 4"` on the laptop
- **THEN** the laptop CLI POSTs `{ "text": "play Radio 4" }` to `/say` on the orchestrator
- **AND** the orchestrator runs the same voice → tool-call → resolver playback chain
- **AND** the laptop CLI prints `heard_text`, the resolved tool, and the playback result identically to the audio path

#### Scenario: Spoken confirmation is orchestrator behavior, not speech-understanding behavior

- **WHEN** `/say` resolves a text utterance to `play_live_radio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator may invoke the local TTS service for a confirmation
- **AND** `radiobox-voice` remains responsible only for utterance-to-command resolution
- **AND** the speech-understanding layer does not call Piper directly

#### Scenario: Orchestrator unreachable from the laptop

- **WHEN** the laptop CLI runs `radiobox listen <wav>` or `radiobox say "..."`
- **AND** the orchestrator at `${RADIOBOX_ORCHESTRATOR_URL}` is unreachable
- **THEN** the laptop CLI exits non-zero with a clear error naming the URL it tried and a remedial hint (start the orchestrator container or override `RADIOBOX_ORCHESTRATOR_URL`)
- **AND** does not crash or stack-trace
