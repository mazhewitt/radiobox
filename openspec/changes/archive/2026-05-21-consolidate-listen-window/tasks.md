## 1. Land the new module alongside the old (no callers migrated) — mac-studio

- [x] 1.1 Create `crates/radiobox-orchestrator/src/listen_window.rs` with a `ListenWindow` struct and a private `WindowState { counter, current, intent, chime_ducked, pending_resume }` behind one `Mutex`. Include module-level doc comments stating the invariants from `design.md` D1–D5 and the watchdog token-CAS safety argument from D4.
- [x] 1.2 Move the `PlaybackIntent` enum and its transition helpers into a `listen_window::intent` submodule. Add a `pub use` re-export at `crate::playback_intent::PlaybackIntent` so existing test imports keep compiling unchanged.
- [x] 1.3 Implement `ListenWindow::new(chime: Arc<ChimeCoordinator>)` (any other deps the watchdog needs go here too) and the public methods: `start(reason) -> ListenToken`, `cancel(Option<ListenToken>) -> CancelOutcome`, `complete(Option<ListenToken>, CompleteOutcome)`, `current() -> Option<ListenToken>`, `note_provider_playing(Provider)`, `note_user_stopped()`, `end_listen_tts_only(Option<ListenToken>)`.
- [x] 1.4 Move the watchdog task spawn into `ListenWindow::start`. The spawned task SHALL read `state.current` under the same mutex and no-op on mismatch, with a `// safety: token CAS — see module doc` comment at the check.
- [x] 1.5 Add module-local unit tests covering: token monotonicity, cancel-then-stale-watchdog is a no-op, complete-then-cancel is a no-op, `note_provider_playing` during a listen window overrides the resume target.
- [x] 1.6 `cargo build -p radiobox-orchestrator` and `cargo test -p radiobox-orchestrator listen_window::` pass. No callers migrated yet — existing tests still pass against the old code path.

## 2. Migrate `/listening/start` and `/listening/cancel` to the new module — mac-studio

- [x] 2.1 In `crates/radiobox-orchestrator/src/http/listening.rs`, replace the body of the `/listening/start` handler so it calls `state.listen_window.start(...)`. The token returned in the response comes from the `ListenToken` value.
- [x] 2.2 Replace `/listening/cancel` body so it calls `state.listen_window.cancel(token)`. Idempotency (no-op on stale or already-ended) is now enforced by the module.
- [x] 2.3 Delete the inline watchdog `tokio::spawn` from `listening.rs` — it now lives inside `ListenWindow::start`.
- [x] 2.4 Run `cargo test -p radiobox-orchestrator http::listening::` and the relevant integration tests. The `/listening/cancel` idempotency tests must pass without assertion changes.

## 3. Migrate `/listen` end-of-listen and TTS-only end paths — mac-studio

- [x] 3.1 In `crates/radiobox-orchestrator/src/http/listen.rs`, replace the end-of-listen step that currently calls `playback_intent::end_listen(...)` and clears `current_listen_token` with a single call to `state.listen_window.complete(token, outcome)`.
- [x] 3.2 In `crates/radiobox-orchestrator/src/http/say.rs`, replace `crate::playback_intent::end_listen(&state, None)` with `state.listen_window.end_listen_tts_only(None)`.
- [x] 3.3 In `crates/radiobox-orchestrator/src/whatsapp_inbound.rs`, replace the equivalent call with `state.listen_window.end_listen_tts_only(None)`.
- [x] 3.4 `cargo test -p radiobox-orchestrator` passes.

## 4. Migrate skill call sites — mac-studio

- [x] 4.1 In `crates/radiobox-orchestrator/src/skills/bbc.rs` (lines around 332 and 374): replace `crate::playback_intent::enter_playing(&ctx.state, Provider::Bbc).await` with `ctx.state.listen_window.note_provider_playing(Provider::Bbc).await`.
- [x] 4.2 In `crates/radiobox-orchestrator/src/skills/spotify.rs` (lines around 339 and 575): the same rename for `Provider::Spotify`.
- [x] 4.3 In `crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` (and `pause_resume_stop.rs`, `restart.rs`, `skip.rs`, `back_to_live.rs` as needed): replace `playback_intent::enter_playing(...)` and `playback_intent::enter_user_stopped(...)` with the `listen_window.note_*` equivalents.
- [x] 4.4 In `crates/radiobox-orchestrator/src/skills/stop_everything.rs`: replace `playback_intent::enter_user_stopped` with `listen_window.note_user_stopped`.
- [x] 4.5 `cargo build -p radiobox-orchestrator` shows no remaining references to `crate::playback_intent::enter_*` or `::end_listen` outside the `listen_window` module itself. `cargo test -p radiobox-orchestrator` passes.

## 5. Collapse `ServerState` and remove the old surface — mac-studio

- [x] 5.1 In `crates/radiobox-orchestrator/src/server.rs`, remove `playback_intent: RwLock<PlaybackIntent>`, `current_listen_token: RwLock<Option<u64>>`, and `listen_token_counter: AtomicU64`. Add `listen_window: Arc<ListenWindow>`. Update the `ServerState::new` constructor accordingly.
- [x] 5.2 In `crates/radiobox-orchestrator/src/chime.rs`, remove `mark_ducked_for_listen` / `is_ducked_for_listen` from the public surface and the `ducked_for_listen: Arc<AtomicBool>` field. The duck flag now lives in `WindowState`. `ChimeCoordinator::restore_or_silence` stays public.
- [x] 5.3 Delete the now-unused free-function surface in `crates/radiobox-orchestrator/src/playback_intent.rs` (`enter_playing`, `enter_user_stopped`, `end_listen`). Keep the file only if a re-export of the `PlaybackIntent` enum is still needed; otherwise delete it and update `lib.rs`.
- [x] 5.4 Update any remaining references in `lib.rs` and integration tests so the crate builds clean.
- [x] 5.5 Grep verification: `git grep -n 'playback_intent::enter\|playback_intent::end_listen\|current_listen_token\|listen_token_counter\|ducked_for_listen' crates/radiobox-orchestrator/` returns no matches outside the `listen_window` module's own source.

## 6. Regression gate and clean-up — mac-studio

- [x] 6.1 `cargo fmt`, `cargo clippy -p radiobox-orchestrator --lib --tests` (no new warnings introduced by this refactor; pre-existing warnings in unrelated build deps and modules remain), and `cargo test -p radiobox-orchestrator` all pass (569/569).
- [x] 6.2 `make test-local` passes.
- [x] 6.3 Named regression tests pass:
      - `chime::tests::restore_after_listen_calls_satellite_chime_restore_when_active` and
        `restore_after_listen_skips_chime_restore_when_chime_no_longer_active` (2/2).
        The `_is_noop_when_not_previously_ducked` and `mark_ducked_for_listen_is_idempotent` tests
        were removed because their target methods are gone — that property is now covered by
        `listen_window::tests::restore_chime_if_ducked_clears_flag_even_when_not_active`.
      - PlaybackIntent state-machine tests under `tests/playback_intent.rs` (9/9), now exercising
        `ListenWindow::{note_provider_playing, note_user_stopped, start, cancel}` instead of the
        deleted free functions.
      - `/listening/cancel` idempotency in `tests/listening_lifecycle.rs` (8/8) —
        `listening_cancel_after_duck_resumes_and_transitions_to_playing` still asserts the second
        cancel is a no-op (`unpause` count stays at 1).
- [x] 6.4 The `crate::playback_intent::PlaybackIntent` re-export is retained as a one-line
      compatibility shim because `tests/playback_intent.rs` and `tests/listening_lifecycle.rs`
      still import the enum at that path. The file (`src/playback_intent.rs`) now contains only
      `pub use crate::listen_window::intent::{PlaybackIntent, PriorState};`.
- [ ] 6.5 `make test-all` passes (UTM end-to-end run) before merge.
