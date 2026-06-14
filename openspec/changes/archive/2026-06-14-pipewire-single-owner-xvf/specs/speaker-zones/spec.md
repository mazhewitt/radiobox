## ADDED Requirements

### Requirement: Sole ownership of the XVF3800 is exclusive and survives reboot

The "PipeWire is the sole owner of the XVF3800 card" invariant SHALL be enforced as **exclusive** ownership by the `radiobox-pipewire` container: no second PipeWire daemon (in particular, a host login-session `pipewire`/`wireplumber`) may claim the card. This invariant SHALL hold — i.e. the `kitchen` zone remains playable — across a satellite **reboot**, and a **USB re-enumeration** of the XVF3800 SHALL NOT allow a second daemon to seize the card. A play to the `kitchen` sink SHALL reach the XVF DAC hardware (the playback PCM opens and clocks samples) rather than succeeding at the graph level while producing silence.

> Scope note: the contention *cause* of re-enumeration wedges (a host daemon grabbing the card) is removed by this requirement. Auto-healing a *contention-free* engine self-wedge after re-enumeration (the udev self-heal, design D4) is deferred to `.scratch/xvf-udev-self-heal-producer-resync/` and is NOT guaranteed by this change.

#### Scenario: Kitchen audio works after a reboot

- **WHEN** the satellite is rebooted and the stack comes back up
- **THEN** the `radiobox-pipewire` container is the only owner of the XVF3800 card (no host-session daemon has claimed it)
- **AND** a voice-feedback play (TTS/earcon) to the `kitchen` zone is audible on the A10
- **AND** the kitchen playback PCM reaches `state: RUNNING` with an advancing `hw_ptr` (not a hung or silent stream)

#### Scenario: No host daemon seizes the card after the XVF re-enumerates

- **WHEN** the XVF3800 re-enumerates on the USB bus while the stack is running (replug or chip reboot)
- **THEN** no host login-session `pipewire`/`wireplumber` claims the card (the host units stay masked, so only the container can own it)
- **AND** the contention failure mode — the container spin-looping on `No such device` because a second daemon holds the card — does not occur
- **NOTE** auto-recovery of a *contention-free* engine self-wedge (the container failing to re-acquire on its own, absent any second daemon) is the deferred D4 self-heal; see `.scratch/xvf-udev-self-heal-producer-resync/`

#### Scenario: A producer play does not hang on a contended card

- **WHEN** a producer (piper TTS, mpv, librespot) plays to the `kitchen` zone
- **THEN** the play opens the XVF sink and completes in bounded time
- **AND** it does NOT block indefinitely waiting for a card held by a second daemon
