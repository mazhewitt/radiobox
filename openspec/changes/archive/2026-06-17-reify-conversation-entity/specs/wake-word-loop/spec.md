## ADDED Requirements

### Requirement: Wake capture mints and dispatches a per-turn epoch

On each wake-word detection that proceeds to a dispatch, the system SHALL associate the capture with a monotonic **epoch** that increases per turn. The epoch is the override/liveness token: a higher epoch supersedes a lower one. The orchestrator's `Conversation` entity is the source of truth for the epoch (it is minted at wake-detect and bumped per turn); the satellite mirrors the current active epoch as a single scalar so it can gate playback locally without a round-trip.

Each capture the satellite POSTs to `/listen` SHALL carry its epoch alongside the existing diagnostic fields (`source`, `capture_ms`, `wake_confidence`, `wake_model`). This is additive to the existing dispatch contract — no existing field changes meaning, and no existing branch is removed. The epoch SHALL also join `turn_id` (and `session_id`) on trace spans so a conversation can be followed across turns.

This requirement does not, on its own, introduce the no-wake follow-up window or any cross-turn semantic state; it introduces only the liveness scalar that the single-response guarantee and the queue-flush requirement below depend on.

#### Scenario: Each wake dispatch carries an increasing epoch

- **WHEN** a wake fires and the satellite dispatches a captured WAV to `/listen`
- **THEN** the dispatch includes the current epoch alongside `source=wakeword` and the existing capture metadata
- **AND** a subsequent wake that supersedes this turn carries a strictly greater epoch
- **AND** the epoch appears on the orchestrator's trace spans next to `turn_id`

#### Scenario: Epoch dispatch is additive to the existing contract

- **WHEN** the satellite POSTs a captured WAV to `/listen` with the new epoch field
- **THEN** the existing `source`, `capture_ms`, `wake_confidence`, and `wake_model` fields are present and unchanged
- **AND** the orchestrator's standard voice pipeline runs exactly as it does today for that capture

### Requirement: Satellite gates playback on the active epoch

The satellite SHALL maintain the current active epoch as a single scalar and SHALL use it to gate result-bearing playback (`POST /play-canned/<id>` and the Piper `/speak` path). When a playback request arrives stamped with an epoch older than the satellite's active epoch, the satellite SHALL drop it (no audio) and log a stale-epoch diagnostic. When a new wake supersedes the current turn, the satellite SHALL advance its active epoch and SHALL stop any still-playing superseded result, generalising the existing handle-tracked kill mechanism (today scoped to `_chime_process` / the chime sink) to all result playback.

This gate is the satellite-side enforcement of the `spoken-response` capability's single-response guarantee. Playback whose epoch equals the active epoch SHALL play exactly as today. The gate SHALL be best-effort and non-fatal: a dropped or killed playback SHALL NOT crash the wake loop and SHALL NOT require the orchestrator command to fail.

#### Scenario: Stale-epoch playback request is dropped

- **WHEN** the satellite's active epoch is E2
- **AND** a `POST /play-canned/<id>` arrives stamped with epoch E1 (E1 < E2)
- **THEN** the satellite does not play the WAV
- **AND** logs a stale-epoch drop diagnostic naming both epochs
- **AND** remains available to serve current-epoch playback and `/chime/*` requests

#### Scenario: Superseding wake kills in-flight superseded playback

- **WHEN** a result for epoch E1 is mid-playback on the canned-ack sink
- **AND** a new wake advances the satellite's active epoch to E2
- **THEN** the satellite stops the E1 playback via the generalised handle-tracked kill
- **AND** subsequent E2 playback is unaffected

#### Scenario: Current-epoch playback is unaffected by the gate

- **WHEN** the satellite's active epoch is E
- **AND** a `POST /play-canned/<id>` arrives stamped with epoch E
- **THEN** the satellite plays the WAV exactly as it does today
- **AND** no stale-epoch diagnostic is logged

### Requirement: Capture queue is flushed after dispatch to prevent ghost wakes

Because dispatch occupies the wake loop while a turn is in flight, microphone audio buffered during that turn (for example, an impatient user re-asking) can otherwise be drained afterwards and replay as a spurious wake. After a turn's dispatch completes, the satellite SHALL flush the buffered capture queue (and/or apply a short post-turn cooldown) so that audio accumulated during the in-flight turn is not replayed as a ghost wake against the next listening window. The flush SHALL discard only audio buffered during the just-finished turn; it SHALL NOT prevent the service from detecting a genuinely new wake spoken after the turn completes.

#### Scenario: Buffered retry audio does not replay as a ghost wake

- **WHEN** a turn is dispatched and, while it is in flight, the user re-asks so that retry audio accumulates in the capture queue
- **AND** the turn completes
- **THEN** the satellite flushes the buffered capture queue (and/or applies the post-turn cooldown)
- **AND** the buffered retry audio is not drained into the detector as a second wake
- **AND** a single response (the live turn's) reaches the speaker rather than two overlapping ones

#### Scenario: A genuinely new wake after the turn still triggers

- **WHEN** a turn has completed and the capture queue has been flushed
- **AND** the user speaks a fresh wake phrase after the turn finished
- **THEN** the service detects the new wake normally
- **AND** opens a capture window for it as usual

### Requirement: A wake matching an in-flight resolving turn does not cancel the good answer

To prevent a self-cancelling echo livelock — where buffered echo of the user's own utterance, or a near-identical re-ask, repeatedly supersedes a correct answer that is still being computed — a wake whose utterance matches a turn that is still resolving SHALL coalesce with that in-flight turn rather than superseding it and killing the good answer. The coalesce decision is owned by the orchestrator's `Conversation` entity (it holds the in-flight turn's utterance and status); the satellite continues to dispatch captures normally. Matching MAY be exact or normalised transcript equivalence (the precise equivalence is a design decision recorded in `design.md`).

The "exactly one response reaches the speaker" guarantee for a coalescing re-ask pair holds **absent a further superseding turn**: a subsequent wake carrying a genuinely DIFFERENT utterance is a new intent and SHALL supersede the coalesced answer normally (the user asked for something else; the older answer is correctly gated out). Coalescing only protects an in-flight answer from a re-ask of the SAME utterance, not from a later different command. A coalesce target is also bounded in time — a turn that has sat resolving implausibly long (beyond the slow-path resolution window) is treated as abandoned and is NOT a valid coalesce target, so a re-ask is never dropped forever against a turn that will never answer.

#### Scenario: Re-ask of an in-flight turn coalesces instead of cancelling

- **WHEN** a turn is still resolving (it has not yet produced a result)
- **AND** a new capture arrives whose utterance matches that in-flight turn's utterance
- **THEN** the orchestrator coalesces the new capture with the in-flight turn
- **AND** does not supersede and kill the still-computing good answer
- **AND** exactly one response for that utterance ultimately reaches the speaker

#### Scenario: A different utterance still supersedes

- **WHEN** a turn is in flight (resolving or already answered)
- **AND** a new wake arrives with a different utterance
- **THEN** the new turn supersedes the old one with a greater epoch
- **AND** the prior turn's response is gated out per the satellite epoch-gate requirement
