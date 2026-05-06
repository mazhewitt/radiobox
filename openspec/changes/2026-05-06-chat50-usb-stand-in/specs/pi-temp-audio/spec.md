## ADDED Requirements

### Requirement: Pi-only opt-in flag for the temporary audio stand-in

Provisioning SHALL accept a `RADIOBOX_PI_TEMP_AUDIO` variable that selects a labelled-temporary mic+speaker configuration on Raspberry Pi hosts. When unset or empty, no `pi-temp-audio` behaviour SHALL apply and existing dev-VM and final-hardware paths SHALL be untouched. The only currently supported value SHALL be `chat50`, denoting a ClearOne Chat 50 USB speakerphone plugged into the Pi.

#### Scenario: Flag unset is a no-op

- **WHEN** `deploy/satellite/provision-guest.sh` runs on any host with `RADIOBOX_PI_TEMP_AUDIO` unset or empty
- **THEN** no `/etc/radiobox/pi-temp-audio.env` file is created
- **AND** `/etc/radiobox/wakeword.env`, `/etc/radiobox/piper.env`, and `/etc/radiobox/resolver.env` are byte-identical to the pre-change baseline for that host
- **AND** all `pi-temp-audio` verifier probes report `skip`

#### Scenario: Flag set to chat50 enables detection branch

- **WHEN** `deploy/satellite/provision-guest.sh` runs on a Pi with `RADIOBOX_PI_TEMP_AUDIO=chat50`
- **AND** a ClearOne Chat 50 is plugged in and enumerated by the kernel
- **THEN** the provisioner enters the Chat 50 detection branch
- **AND** writes `/etc/radiobox/pi-temp-audio.env`
- **AND** re-renders the wakeword, piper, and resolver env files to point at the resolved ALSA device

#### Scenario: Flag set to chat50 with no device fails fast

- **WHEN** `deploy/satellite/provision-guest.sh` runs with `RADIOBOX_PI_TEMP_AUDIO=chat50`
- **AND** no Chat 50 is enumerated by `lsusb` or visible in `aplay -l`
- **THEN** the provisioner exits non-zero
- **AND** prints a clear "Chat 50 not enumerated" message naming the expected USB vendor/product and pointing at this change's swap-out instructions

#### Scenario: Unknown flag value is rejected

- **WHEN** `deploy/satellite/provision-guest.sh` runs with `RADIOBOX_PI_TEMP_AUDIO=<anything-other-than-chat50-or-empty>`
- **THEN** the provisioner exits non-zero with a clear "unsupported pi-temp-audio device" message

### Requirement: Chat 50 is detected by USB identifier with ALSA-name fallback

The provisioner SHALL match the Chat 50 first by USB vendor/product ID (recorded in the provisioner against the actual unit at install time) and, on failure, by an ALSA card name containing `Chat` or `ClearOne`. The matched USB device SHALL be resolved to its ALSA card index from `aplay -l` or `/proc/asound/cards`. Detection SHALL run at provision time, not at unit-start time, so the resolved card index is captured as a static value in the env file.

#### Scenario: Detection prefers USB identifier

- **WHEN** the provisioner runs with `RADIOBOX_PI_TEMP_AUDIO=chat50`
- **AND** `lsusb` shows the configured Chat 50 vendor/product
- **THEN** the provisioner records the matching ALSA card index in `pi-temp-audio.env`
- **AND** does not fall through to the name-based match

#### Scenario: Detection falls back to ALSA card name

- **WHEN** the configured USB vendor/product does not match any device returned by `lsusb`
- **AND** `aplay -l` lists a card whose name contains `Chat` or `ClearOne`
- **THEN** the provisioner records that card's index in `pi-temp-audio.env`
- **AND** logs a warning that the USB-identifier path did not match (so the canonical ID can be updated for future Pis)

### Requirement: Env-file templating routes existing knobs at the Chat 50

The provisioner SHALL re-render the existing wakeword, piper, and resolver env files so that their existing ALSA-related variables resolve to the Chat 50's `plughw:<index>,0` device when `RADIOBOX_PI_TEMP_AUDIO=chat50`. No edits SHALL be made to the static Quadlet `.container` sources, the orchestrator binary, the resolver service code, the Piper wrapper code, or the wakeword Python entrypoint as part of this capability.

#### Scenario: Wakeword capture device is set from pi-temp-audio.env

- **WHEN** `RADIOBOX_PI_TEMP_AUDIO=chat50` and the Chat 50 resolves to card index N
- **THEN** `/etc/radiobox/wakeword.env` contains `RADIOBOX_WAKE_CAPTURE_DEVICE=plughw:N,0`
- **AND** `radiobox-wakeword.service` opens that device on start

#### Scenario: Piper plays through the Chat 50

- **WHEN** `RADIOBOX_PI_TEMP_AUDIO=chat50` and the Chat 50 resolves to card index N
- **THEN** `/etc/radiobox/piper.env` contains `RADIOBOX_TTS_AUDIO_OUT=alsa` and `RADIOBOX_TTS_AUDIO_DEVICE=plughw:N,0`
- **AND** Piper's `aplay` invocation uses `-D plughw:N,0` so synthesised speech is routed to the Chat 50

#### Scenario: Resolver/mpv plays through the Chat 50

- **WHEN** `RADIOBOX_PI_TEMP_AUDIO=chat50` and the Chat 50 resolves to card index N
- **THEN** `/etc/radiobox/resolver.env` contains an mpv audio-device hint that resolves to `alsa/plughw:N,0`
- **AND** mpv's stream output is routed to the Chat 50 speaker

#### Scenario: No application-code is touched by this capability

- **WHEN** an operator runs `git diff --stat <pre-change-ref>...HEAD -- crates/ resolver/src/ tts/src/ satellite/src/`
- **THEN** the diff is empty
- **AND** all changes for this capability live under `deploy/satellite/` and `openspec/`

### Requirement: Coexistence on a single shared /dev/snd

The wakeword, Piper, and resolver/mpv containers SHALL all use the same shared Chat 50 ALSA device concurrently without contention beyond what ALSA's plug layer (`dmix`/`dsnoop`) handles natively. The existing `audio-duck-on-wake` flow SHALL remain the canonical mitigation for speaker-to-mic bleed; the Chat 50's hardware AEC is opportunistic and SHALL NOT be relied on by any requirement in this or any other capability.

#### Scenario: All three containers run together against the Chat 50

- **WHEN** `radiobox-wakeword.service`, `radiobox-piper.service`, and `radiobox-resolver.service` are all active on the Pi
- **AND** `RADIOBOX_PI_TEMP_AUDIO=chat50` and the Chat 50 is the active output device
- **AND** the resolver is playing BBC Radio 4
- **THEN** wakeword captures audio without ALSA contention errors
- **AND** Piper can synthesise a confirmation phrase that plays through the Chat 50 without a hard switch from the BBC stream
- **AND** none of the three services exit due to ALSA contention

#### Scenario: Ducking flow is unchanged

- **WHEN** wake detection fires while the Chat 50 is playing BBC Radio 4
- **THEN** the wakeword service follows the standard pause-then-boop-then-capture flow defined by `audio-duck-on-wake`
- **AND** capture begins after the boop completes
- **AND** the Chat 50's hardware AEC is not relied on for correctness — any reduction in self-trigger is treated as a bonus, not a guarantee

### Requirement: Verifier covers Chat 50 detection, capture, playback, and round-trip

`deploy/satellite/verify.sh` SHALL include probes that exercise (1) Chat 50 enumeration and ALSA visibility, (2) capture via `arecord` against the resolved device, (3) playback via `aplay` against the resolved device with an operator-confirmed audibility note, (4) the existing wakeword fixture round-trip with all three containers consuming the Chat 50, and (5) a documented manual live-mic round-trip. All probes SHALL report `skip` when `RADIOBOX_PI_TEMP_AUDIO` is unset.

#### Scenario: Detection probe passes when env file matches a real card

- **WHEN** `RADIOBOX_PI_TEMP_AUDIO=chat50` and `/etc/radiobox/pi-temp-audio.env` records card index N
- **AND** `aplay -l` lists a card at index N whose name contains `Chat` or `ClearOne`
- **THEN** the detection probe passes

#### Scenario: Capture probe records a non-empty WAV

- **WHEN** the verifier runs the capture probe with `RADIOBOX_PI_TEMP_AUDIO=chat50`
- **THEN** `arecord` against the resolved capture device exits 0
- **AND** the resulting file is non-empty

#### Scenario: Playback probe defers audibility to the operator

- **WHEN** the verifier runs the playback probe with `RADIOBOX_PI_TEMP_AUDIO=chat50`
- **THEN** `aplay` against the resolved playback device exits 0
- **AND** the verifier prints "AUDIBLE CHECK REQUIRED — confirm the Chat 50 produced sound"
- **AND** does not fail the probe on the basis of audibility alone

#### Scenario: Concurrent fixture round-trip continues to pass

- **WHEN** the verifier re-runs `deploy/satellite/tests/wakeword-fixture-e2e.sh` with all three containers consuming the Chat 50
- **THEN** the script exits 0
- **AND** resolver `/state` reports `playing` for the expected station

#### Scenario: Manual live-mic round-trip is documented, not auto-asserted

- **WHEN** the verifier reaches the live-mic probe
- **THEN** it prints an operator checklist (speak the wake phrase + "play Radio 4" at ~30 cm; expect boop, then audio within 10 s; then "Hey Jarvis stop")
- **AND** it does not auto-fail when the operator is not present

#### Scenario: Probes skip cleanly when the flag is unset

- **WHEN** `RADIOBOX_PI_TEMP_AUDIO` is unset on the host
- **AND** the verifier runs
- **THEN** every `pi-temp-audio` probe reports `skip` with a clear "Pi temp audio not enabled" message
- **AND** none of them report `fail`

### Requirement: Documented swap-out when ReSpeaker arrives

This capability SHALL be removable as a single unit by archiving the capability spec, deleting the provisioner detection branch, and clearing `RADIOBOX_PI_TEMP_AUDIO` on the Pi inventory. The repository SHALL document this swap-out procedure in `deploy/satellite/README.md`.

#### Scenario: Swap-out instructions are present in the deploy README

- **WHEN** an operator opens `deploy/satellite/README.md`
- **THEN** a section titled "Pi temporary audio (Chat 50)" is present
- **AND** it documents the three-step swap-out: archive the capability, delete the detection branch, set `RADIOBOX_PI_TEMP_AUDIO=` empty and re-provision

#### Scenario: Removal is purely subtractive

- **WHEN** the swap-out change is prepared (after ReSpeaker arrival)
- **THEN** no orchestrator, resolver, Piper, or wakeword application-code change is required
- **AND** the diff is limited to `deploy/satellite/` and `openspec/`

### Requirement: Known limitations are recorded with the capability

The capability spec SHALL record the Chat 50's known audio-quality limitations so operators understand the scope of what this stand-in does and does not deliver. These limitations SHALL NOT be treated as bugs for this capability.

#### Scenario: Speaker quality is voice-tuned, not music-tuned

- **WHEN** an operator plays a music station through the Chat 50
- **THEN** audio output is mono and bass-light by design of the device
- **AND** this is recorded in the README and in this spec as expected behaviour
- **AND** music-quality validation is deferred to the ReSpeaker / dedicated-speaker bringup

#### Scenario: Mic is omnidirectional close-talk, not far-field

- **WHEN** an operator speaks the wake phrase from across a room (>2 m) into the Chat 50
- **THEN** wake-detection reliability may be lower than expected
- **AND** this is recorded as a known limitation; far-field reliability is a ReSpeaker XVF3800 concern

#### Scenario: Hardware AEC is opportunistic, not guaranteed

- **WHEN** the Chat 50 is playing BBC speech and the user speaks the wake phrase
- **THEN** the hardware AEC may reduce speaker-to-mic bleed prior to the pause acknowledgement
- **AND** any wake-self-trigger events observed are recorded as observations for the AEC arc, not as failures of this capability
