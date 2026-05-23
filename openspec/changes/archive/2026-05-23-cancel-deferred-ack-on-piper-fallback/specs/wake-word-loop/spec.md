## ADDED Requirements

### Requirement: Satellite exposes a loopback `POST /cancel-ack` endpoint

The satellite's loopback HTTP server (alongside `GET /health`, `POST /chime/start`, `POST /chime/stop`, `POST /play-canned/<id>`) SHALL expose `POST /cancel-ack`. The endpoint SHALL invoke the same `cancel_pending_ack` helper used by `/play-canned/<id>` (with reason `orchestrator_speech`) and SHALL return HTTP 202 unconditionally — including when no deferred ack is currently armed (idempotent no-op). The endpoint SHALL accept an empty body and SHALL ignore any body sent. The endpoint SHALL bind to root-netns loopback only and SHALL NOT be exposed on the LAN, matching the binding scope of `/health` and `/play-canned/<id>`.

When called while the deferred ack timer is armed, the satellite SHALL cancel the timer before it fires, SHALL log `ack.cancelled_by_orchestrator_speech` at INFO, and SHALL return 202. When called while the deferred ack is already mid-playback (timer fired), the satellite SHALL NOT interrupt the ack — the existing "ack plays to completion" rule from "Speech-end tick and deferred speech ack" applies — and SHALL still return 202. When called while no ack is armed (no wake event in flight, or already cancelled), the satellite SHALL return 202 without logging an error.

#### Scenario: Cancel-ack while armed cancels the timer

- **WHEN** the satellite has scheduled a deferred ack at `T_end + RADIOBOX_ACK_GRACE_MS`
- **AND** the orchestrator POSTs `/cancel-ack` at `T_end + 200 ms`
- **THEN** the satellite cancels the pending timer before it fires
- **AND** the satellite returns HTTP 202
- **AND** the satellite logs `ack.cancelled_by_orchestrator_speech` at INFO
- **AND** no ack WAV is played for this turn

#### Scenario: Cancel-ack with no armed timer is a no-op

- **WHEN** no wake event is in flight (no deferred ack armed)
- **AND** the orchestrator POSTs `/cancel-ack`
- **THEN** the satellite returns HTTP 202
- **AND** does not log an error
- **AND** does not affect any subsequent turn

#### Scenario: Cancel-ack while ack is mid-playback does not interrupt

- **WHEN** the deferred ack has fired and is mid-playback
- **AND** the orchestrator POSTs `/cancel-ack`
- **THEN** the satellite does NOT stop the ack mid-playback
- **AND** the satellite returns HTTP 202
- **AND** the ack WAV plays to completion (same semantics as the existing "ack plays to completion" rule)

#### Scenario: Cancel-ack endpoint is loopback-only

- **WHEN** the satellite is running with the loopback HTTP server bound
- **AND** an external host attempts to POST `/cancel-ack` over the LAN
- **THEN** the connection is refused (the endpoint is bound to root-netns loopback only)

## MODIFIED Requirements

### Requirement: Speech-end tick and deferred speech ack

When the VAD-endpointed first-window capture loop terminates with `speech_seen=true` and `no_speech_bailed=false` (i.e. the main wake → speech-end branch), the satellite SHALL:

1. **Play a speech-end tick** — a short non-speech cue from `sounds/canned/tick.wav` on the canned-ack ALSA sink, in a background thread, immediately on speech-end. The tick SHALL be sonically distinct from the wake boop (different pitch contour, envelope, duration) so the user does not confuse them after a wake-then-bail-then-retry sequence. The tick SHALL be ≤120 ms long so it cannot collide audibly with any subsequent result WAV.
2. **Schedule a deferred speech ack** — a randomly-selected WAV from the existing `[acks]` phrase set (`right_you_are`, `aye_alright`, `will_do`) is scheduled to fire on the canned-ack ALSA sink after `RADIOBOX_ACK_GRACE_MS` ms (default **1500 ms**) — IF and only IF no result-bearing dispatch has arrived from the orchestrator before the timer fires.

Both cues SHALL be non-blocking with respect to the `/listen` upload: the dispatch SHALL fire in parallel and SHALL NOT wait for either cue.

The deferred speech ack timer SHALL be **cancelled before firing** by any of the following result-bearing arrivals:

- A POST to `/play-canned/<id>` (orchestrator-driven canned confirmation).
- A POST to `/cancel-ack` (orchestrator-driven Piper-fallback suppression — used when the orchestrator has decided the response will be Piper-rendered prose that does not route through the satellite).

Once the deferred ack has started playing (i.e. the timer fired), it SHALL play to completion. The satellite SHALL NOT stop the ack mid-playback in response to a subsequent result-bearing arrival.

The tick SHALL be suppressed (NOT played) on these branches:

- **`wake.capture_after_boop`** — the late-boop already provided the "I'm listening" feedback for the second capture window, so a tick on the second-window speech-end would be a third cue in a short span.
- **Preroll-rescue dispatch** — the user already finished speaking before the wake fired; there is no "speech-end" moment for the user to anchor a cue to.

The deferred speech ack SHALL be:

- **Suppressed on `wake.capture_after_boop`** with successful second-window dispatch — same rationale as the tick suppression above; the result still plays on success.
- **Still scheduled on preroll-rescue dispatch** — there is a window in which the orchestrator might be slow, and the deferred ack at +1500 ms provides the "still working" cue.
- **Suppressed on no-speech bail branches** (`wake.no_speech_bailed`, `wake.no_speech_after_boop`) — no speech was captured, nothing to acknowledge.

Tick playback failure (no audio device, ALSA error, busy sink) SHALL be logged at WARN and SHALL NOT block the dispatch or the deferred-ack scheduling. Deferred-ack playback failure SHALL be logged at WARN and SHALL NOT crash the wake-word loop.

The tick and the deferred ack SHALL share the canned-ack ALSA sink (the `plug_C50` alias by default, overridable via `RADIOBOX_ACK_DEVICE`) — the same sink used today for the existing canned-ack family.

`RADIOBOX_TICK_ENABLED` (default `true`) is a master kill-switch for the tick. `RADIOBOX_TICK_VOLUME_DB` (default `0`) is the dB gain applied at playback time relative to the baked level — positive louder, negative quieter (the baked level is already −3 dB relative to the boop, so positive gain past the baked headroom will clip).

#### Scenario: Tick plays on speech-end and deferred ack is scheduled (alsa mode)

- **WHEN** the wake-word loop detects wake at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms
- **AND** the VAD reports speech-end with `speech_seen=true` at time `T_end = T + S + RADIOBOX_WAKE_VAD_TAIL_MS`
- **THEN** the satellite plays `sounds/canned/tick.wav` through the canned-ack ALSA sink without blocking the dispatch
- **AND** the satellite schedules one of `aye_alright` / `right_you_are` / `will_do` (chosen uniformly at random) to fire at `T_end + RADIOBOX_ACK_GRACE_MS`
- **AND** the satellite dispatches the captured WAV to `/listen` in parallel

#### Scenario: Fast canned result cancels the deferred ack before it fires

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** the orchestrator POSTs `/play-canned/playing_radio_4` at `T_end + 600 ms`
- **THEN** the satellite cancels the pending deferred-ack timer before it fires
- **AND** the satellite plays `sounds/canned/playing_radio_4.wav` on the canned-ack ALSA sink
- **AND** no ack WAV (`aye_alright` / `right_you_are` / `will_do`) is played for this turn
- **AND** the satellite logs `ack.cancelled_by_result` at INFO

#### Scenario: Piper-fallback cancel-ack suppresses the deferred ack on dynamic-prose turns

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** the orchestrator decides the response is Piper-rendered prose (e.g. waste-collection answer, weather summary) and POSTs `/cancel-ack` at `T_end + 700 ms`
- **THEN** the satellite cancels the pending deferred-ack timer before it fires
- **AND** the satellite returns HTTP 202
- **AND** no ack WAV is played for this turn
- **AND** the Piper-rendered prose (which does NOT route through the satellite) plays on its own audio sink without colliding with an ack

#### Scenario: Slow LLM turn fires the deferred ack, then the result

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** no result-bearing dispatch arrives within `RADIOBOX_ACK_GRACE_MS` of `T_end`
- **THEN** the satellite plays the scheduled ack WAV on the canned-ack ALSA sink at `T_end + 1500 ms`
- **AND** the satellite logs `ack.fired_deferred` at INFO
- **AND** when the orchestrator's result-bearing dispatch eventually arrives, the satellite plays the result WAV on the canned-ack ALSA sink without cancelling the ack (the ack has already fired and plays to completion)

#### Scenario: Result arrives after deferred ack has started playing

- **WHEN** the deferred ack has fired and is mid-playback
- **AND** the orchestrator POSTs `/play-canned/<id>` while the ack WAV is still playing
- **THEN** the satellite does NOT stop the ack mid-playback
- **AND** the satellite logs `ack.fired_then_result_inside_window` at INFO (with the elapsed ms since ack-fire) for post-deploy threshold tuning
- **AND** the result WAV plays after the ack completes (sink is serialised within the canned-ack ALSA sink's queue)

#### Scenario: Tick is sonically distinct from the boop

- **WHEN** the satellite is built and the asset `sounds/canned/tick.wav` is committed
- **THEN** the tick WAV duration SHALL be ≤120 ms
- **AND** the tick WAV's dominant pitch contour SHALL be descending (peak frequency at the start, lower at the end)
- **AND** the boop WAV's dominant pitch contour SHALL remain rising (unchanged from today)
- **AND** the tick WAV's centre frequency SHALL differ from the boop WAV's centre frequency by ≥200 Hz
- **AND** the tick WAV's amplitude envelope SHALL be percussive (fast attack, fast decay) — not the sustained sine of the boop

#### Scenario: Tick is suppressed on after-boop second-window dispatch

- **WHEN** the first-window VAD bails on no-speech
- **AND** the late-boop fires and the second window captures speech with `speech_seen=true`
- **THEN** the satellite does NOT play the speech-end tick
- **AND** the satellite does NOT schedule the deferred speech ack
- **AND** the satellite dispatches the second-window WAV to `/listen` as normal

#### Scenario: Tick is suppressed on preroll-rescue dispatch; deferred ack is still scheduled

- **WHEN** the first-window VAD bails on no-speech
- **AND** the preroll-rescue gate fires and dispatches the preroll-only WAV to `/listen`
- **THEN** the satellite does NOT play the speech-end tick (no user-anchored speech-end moment)
- **AND** the satellite SHALL schedule the deferred speech ack at `T_rescue_dispatch + RADIOBOX_ACK_GRACE_MS`
- **AND** the deferred ack is cancelled by the orchestrator's result-bearing dispatch under the same rules as the main branch

#### Scenario: No cues on no-speech bail branches

- **WHEN** the wake word is detected but the first window bails on no-speech AND the preroll-rescue gate does NOT fire
- **THEN** the satellite SHALL NOT play the speech-end tick on the first-window bail (the late-boop is the cue for this branch)
- **AND** SHALL NOT schedule the deferred speech ack
- **WHEN** the second (after-boop) window also bails on no-speech
- **THEN** the satellite SHALL NOT play any tick or ack
- **AND** the satellite logs `wake.no_speech_after_boop` per the existing late-boop requirement

#### Scenario: Tick playback failure does not block dispatch or ack scheduling

- **WHEN** the satellite attempts to play the tick on speech-end
- **AND** the audio sink is unavailable (no `/dev/snd`, ALSA error, or device busy)
- **THEN** the satellite logs a tick-playback diagnostic at WARN
- **AND** still dispatches the captured WAV to `/listen` normally
- **AND** still schedules the deferred speech ack on the standard timer

#### Scenario: Tick can be disabled by configuration

- **WHEN** the satellite is started with `RADIOBOX_TICK_ENABLED=false`
- **AND** a speech-end event occurs on the main wake-capture branch
- **THEN** the satellite does NOT play the tick
- **AND** the satellite still schedules the deferred speech ack on the standard timer
