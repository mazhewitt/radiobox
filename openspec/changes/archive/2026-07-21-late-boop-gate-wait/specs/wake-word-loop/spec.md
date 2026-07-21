# wake-word-loop delta

## MODIFIED Requirements

### Requirement: Late-boop cue and boop-then-listen second window

(Adds the warm-up gate wait; the rest of the requirement is unchanged.)

Before playing the late-boop, if the speaker warm-up (capability
`speaker-warmup`) is still in flight at the no-speech bail, the service
SHALL defer the boop until the gate-open lead-in has elapsed —
`min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)` measured from the warm-up's
start, cumulative across superseding wakes (a re-wake that restarts the
poke does not reset the clock) — so the cue lands after the amplifier's
signal-sense gate has opened. Warm turns (warm-up already ended, skipped,
or never started) SHALL add no delay, and the second window's no-speech
clock SHALL start from when the boop actually plays.

#### Scenario: Cold-turn boop waits for the amplifier gate

- **WHEN** the first wake after a long idle fires the speaker warm-up poke
- **AND** the first-window VAD bails on no-speech while the warm-up is still in flight
- **THEN** the service defers the boop until the gate-open lead-in has elapsed from the warm-up's start
- **AND** the second window's no-speech clock starts from the deferred boop's actual play
- **AND** a superseding re-wake during the poke does not reset the lead-in clock

#### Scenario: Warm-turn boop is not delayed

- **WHEN** a wake fires while the warm-up is already ended, skipped, or not needed
- **AND** the first-window VAD bails on no-speech
- **THEN** the boop plays with no added gate wait
