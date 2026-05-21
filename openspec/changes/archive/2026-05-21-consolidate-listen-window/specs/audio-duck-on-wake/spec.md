## ADDED Requirements

### Requirement: Listen-window state is owned by a single orchestrator module

The orchestrator SHALL manage the listen-window lifecycle — token mint, intent transition (idle / playing / user-stopped / listening), the chime "ducked-for-listen" flag, and the watchdog task — through a single owning module. Every entry point that observes or mutates this state (`POST /listening/start`, `POST /listening/cancel`, `POST /listen`, the watchdog timeout task, TTS-only end-of-listen paths in `say.rs` and `whatsapp_inbound.rs`, and skill dispatch sites that record a provider as currently playing) SHALL reach the state only through this module's interface — never via separate `ServerState` fields, free functions, or coordinator flags.

This is a structural invariant making the safety arguments from the archived `playback-intent-state-machine` design (atomic token claim, "duck iff we will restore", watchdog keyed by token, end-of-listen single-fire) enforceable by one module rather than implicit across call sites. It does NOT change any externally observable behaviour — the existing scenarios in this spec (token round-trip, cancel idempotency, stale-watchdog rejection, chime restore/silence) continue to apply byte-for-byte.

#### Scenario: ServerState exposes a single listen-window handle

- **WHEN** a contributor inspects `ServerState` in the orchestrator crate
- **THEN** there is exactly one field carrying listen-window state (a handle to the owning module — e.g. `listen_window: Arc<ListenWindow>`)
- **AND** there is no separate `playback_intent`, `current_listen_token`, or `listen_token_counter` field on `ServerState`
- **AND** the chime coordinator does not expose a `ducked_for_listen` flag on its public surface — the duck-state bookkeeping lives inside the listen-window module

#### Scenario: All HTTP and watchdog entry points route through the single module

- **WHEN** a contributor greps the orchestrator crate for direct manipulation of the token counter, the `PlaybackIntent` enum, or the chime duck flag
- **THEN** every match is inside the owning module's source file
- **AND** `http/listening.rs`, `http/listen.rs`, `http/say.rs`, `whatsapp_inbound.rs`, the watchdog task, and skills that record a provider as playing call only the module's public methods (`start`, `cancel`, `complete`, `current`, `note_provider_playing`, `note_user_stopped`, `end_listen_tts_only`)

#### Scenario: All pre-existing listen-window scenarios still pass

- **WHEN** the orchestrator's listen-window tests run after the refactor — `chime::tests::restore_after_listen_*`, the `PlaybackIntent` state-machine tests, and the `/listening/cancel` idempotency tests in `http/listening.rs`
- **THEN** every assertion passes without modification
- **AND** the spec scenarios already defined in this capability (cancel idempotency, stale-watchdog rejection, chime restore-or-silence) continue to hold against the refactored implementation
