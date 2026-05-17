## MODIFIED Requirements

### Requirement: AEC reference stream includes post-duck playback level

When the wakeword service runs on hardware with hardware AEC available (e.g. ReSpeaker XVF3800), the AEC reference stream provided to the AEC engine during the VAD-endpointed capture window SHALL reflect the **post-duck** playback level on the resolver, not the pre-duck level. This requirement is asserted to constrain hardware-routing work — implementation lives in the hardware-integration change that wires the AEC reference stream.

On the Pi production deployment, the ReSpeaker XVF3800 satisfies this requirement intrinsically: the XMOS DSP's AEC reference is the device's own analog output, and all satellite playback (resolver mpv, Piper TTS, canned ack, voice-timers chime) routes through the XVF3800's USB-Audio playback endpoint and emerges from its 3.5 mm jack into the downstream amplified speaker. Any audio reaching the speaker via a path that bypasses the XVF3800's playback endpoint (e.g. an alternative WiFi or Bluetooth input on the amplified speaker) would not be present in the AEC reference and SHALL NOT be enabled on the production deployment.

#### Scenario: AEC reference matches ducked playback level

- **WHEN** music is playing through the resolver at full volume
- **AND** a wake-word detection fires and `/listening/start` ducks the playback to the configured ducked level
- **AND** the satellite hardware supplies an AEC reference signal to its DSP
- **THEN** the AEC reference signal during the capture window matches the ducked playback level
- **AND** the captured WAV is processed against that reference (residual music is suppressed accordingly)

#### Scenario: Wake stop captured cleanly on XVF3800 with radio at full volume

- **WHEN** the Pi runs the ReSpeaker XVF3800 on its default USB-plug-and-play firmware with playback routed through its 3.5 mm jack into the downstream amplified speaker
- **AND** Radio 4 (or any live BBC stream) is playing through the resolver at full (un-ducked) host volume
- **AND** a user says "hey jarvis stop" within typical near-field distance (≤2 m)
- **THEN** the wakeword service detects the wake at time T
- **AND** the dispatched WAV (preroll-prepended capture per the "Pre-capture preroll buffer" requirement) transcribes via the standard ASR pipeline to "hey jarvis stop" (or a close ASR variant of that command)
- **AND** the transcript does NOT contain words or phrases from the radio content that was playing at time T
- **AND** the orchestrator's wake-phrase strip + playback_control routing executes `stop` against the resolver without confusion from radio-derived tokens
