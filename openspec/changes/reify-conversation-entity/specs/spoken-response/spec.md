## ADDED Requirements

### Requirement: Spoken responses carry their originating turn epoch and superseded responses do not reach the speaker

Every spoken or canned response the orchestrator produces SHALL be associated with the **epoch** of the turn that produced it. The epoch is the monotonic per-turn liveness token minted at wake-detect and owned by the orchestrator's `Conversation` entity (see the `wake-word-loop` capability's per-turn epoch requirement). The system SHALL guarantee that **at most one turn's response reaches the speaker**: when a newer turn has superseded an older one, the older turn's response SHALL NOT play, even if the older turn's resolve/synthesis completed after the newer turn began.

The two spoken-output paths reach the speaker by different routes, so each is gated at the point that owns its audio. A response is *superseded* when its turn epoch is older than the active epoch at the moment the response would play:

- **Canned short-circuit (`POST /play-canned/<id>`)** flows through the satellite, which owns the speaker sink. The orchestrator SHALL stamp the originating turn epoch on the request, and the **satellite** SHALL drop a stale-epoch request (no audio) — so that a slow orchestrator round-trip cannot cause two overlapping canned responses.
- **Piper prose (`/speak`)** does NOT flow through the satellite (it is synthesised and played by the separate Piper TTS service). The **orchestrator** SHALL therefore gate this path at the dispatch point: before invoking Piper for a turn's answer, it SHALL compare the turn's epoch against the live `Conversation` epoch and SHALL skip synthesis when the turn has been superseded. The orchestrator MAY still propagate the epoch to the Piper service as metadata, but the authoritative Piper gate is the orchestrator-side supersede check.

This split does not change the orchestrator's response envelope or its TTS diagnostics — the epoch is dispatch metadata; a dropped-at-satellite canned response is reported by the satellite, and a skipped-at-orchestrator Piper response is reflected in the orchestrator's TTS diagnostic, not by turning the command into a failure.

This guarantee is the single-response half of reifying the conversation entity; it covers the overlapping-response bug where a slow turn plus an impatient retry produced two responses colliding on the speaker.

#### Scenario: Stale-epoch confirmation is dropped instead of overlapping

- **WHEN** turn 1 (epoch E1) runs the slow LLM fallthrough and the user re-asks, minting turn 2 (epoch E2 > E1)
- **AND** turn 1's resolve finally completes and the orchestrator POSTs `/play-canned/<id>` stamped with epoch E1
- **AND** the satellite's active epoch is already E2
- **THEN** the satellite does NOT play turn 1's response
- **AND** only turn 2's response reaches the speaker
- **AND** the satellite logs the dropped-stale-response diagnostic with both epochs

#### Scenario: Current-epoch response plays normally

- **WHEN** the orchestrator POSTs `/play-canned/<id>` stamped with epoch E (or invokes Piper `/speak` for the turn whose epoch is E)
- **AND** the active epoch is still E (no superseding wake has occurred)
- **THEN** the response plays as today — the satellite plays the canned WAV; the orchestrator invokes Piper
- **AND** the response envelope and TTS diagnostics are unchanged from the pre-epoch behaviour

#### Scenario: Superseded Piper prose is skipped at the orchestrator

- **WHEN** turn 1 (epoch E1) falls through to Piper prose and, while turn 1 is still resolving/synthesising, a new wake mints turn 2 (epoch E2 > E1) so the live `Conversation` epoch advances to E2
- **AND** turn 1 reaches its Piper `/speak` dispatch point
- **THEN** the orchestrator observes that turn 1's epoch is older than the live epoch and SKIPS the Piper synthesis for turn 1
- **AND** turn 1's prose never reaches the Piper service or the speaker
- **AND** the skip is reflected in turn 1's TTS diagnostic rather than as a command failure

#### Scenario: Superseding wake silences the prior turn's in-flight canned playback

- **WHEN** turn 1's canned response has begun playing on the satellite speaker
- **AND** a new wake fires, minting turn 2 with a newer epoch, and the satellite's active epoch advances
- **THEN** the satellite stops turn 1's still-playing response on supersede
- **AND** turn 2's response is the only one the user continues to hear
