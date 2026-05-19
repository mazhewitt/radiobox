## Context

Today the orchestrator's pause/resume logic is spread across three places that don't know about each other:

1. **`/listening/start` handler** ([`crates/radiobox-orchestrator/src/http.rs`](../../../crates/radiobox-orchestrator/src/http.rs)) pauses based on `current_provider` (Spotify, BBC, or chime-duck).
2. **Per-skill `should_unpause_after: bool`** ([`crates/radiobox-orchestrator/src/skills/*.rs`](../../../crates/radiobox-orchestrator/src/skills/)) hardcodes resume policy by skill type — weather/now_playing/BBC = true; shopping/stop/spotify-pause = false.
3. **`finalize_listen_error`** unconditionally calls `attempt_implicit_unpause` regardless of why the error happened.

The user model is "I told it to stop, so it should stay stopped." The code model is "this skill always wants playback back." When the two disagree the user loses, and that's the bug.

A fourth gap: the satellite's no-speech and after-boop bail paths don't tell the orchestrator anything ([`satellite/src/wakeword.py:1257`](../../../satellite/src/wakeword.py#L1257)). The orchestrator's `/listening/start` pause has no symmetric end signal, so a false wake leaves the pause orphaned.

## Goals / Non-Goals

**Goals:**

- Make user-stopped state durable across follow-up turns regardless of which skill runs next.
- Close the false-wake-paused window: pause from a `/listening/start` always has a definite end (cancel, listen-complete, or watchdog timeout).
- Concentrate playback-resume policy in one module, not scattered across skills.
- Keep the public API stable: `/listening/start` and `/listen` request/response shapes are unchanged. The only new HTTP surface is `POST /listening/cancel`.
- Ship as one change touching orchestrator + satellite, deployable in one rollout.

**Non-Goals:**

- Changing what "Stop" means on Spotify (still maps to `spotify_client.pause()`; separate issue).
- Persisting playback intent across orchestrator restarts (in-memory only, same as `current_provider` today).
- Replacing the timer-chime duck path — that lives in the `chime` coordinator and continues to operate independently.
- Touching the resolver / mpv / TypeScript playback module — that's the [D] cluster's territory.
- Adding a "previous-turn skill" prior to the picker / aggregator. Continued-conversation state belongs to a future change.

## Decisions

### D1. Single in-memory state machine, not derived flags

Introduce one struct holding the orchestrator's view of playback intent:

```rust
enum PlaybackIntent {
    Idle,                 // no provider has played; no duck owed
    Playing,              // a provider is actively playing
    ListenDucked {        // /listening/start paused us; we owe a resume
        prior: PriorState, // Playing
    },
    UserStopped,          // user said stop/pause; do NOT auto-resume
}

struct PriorState {
    provider: Provider,   // Bbc or Spotify
    // No track / position — resolver already preserves position on pause
}
```

Stored on `ServerState` behind an `RwLock`, alongside `current_provider`. The two are related but separable: `current_provider` is "who owns the audio if it played", `PlaybackIntent` is "what should we do at end-of-listen". Keeping them separate avoids conflating "Spotify is the owner" with "Spotify is currently paused".

**Alternatives considered:**

- *Boolean flag `last_pause_was_user_initiated`*. Rejected: doesn't model the false-wake/orphan case cleanly. We need to distinguish "no listen in flight" from "listen in flight, ducked".
- *Derive intent from resolver state + Spotify Web API state*. Rejected: requires synchronous calls to two services on every relevant decision; loses information (the resolver can't tell us *why* it's paused).

### D2. Resume policy lives in `end_listen`, not in skills

Replace the per-skill `should_unpause_after: bool` with a single `end_listen()` function called once at the end of every `/listen` (success or failure):

```rust
async fn end_listen(state: &ServerState) {
    let mut intent = state.playback_intent.write().await;
    match *intent {
        PlaybackIntent::ListenDucked { ref prior } => {
            resume_for_provider(prior.provider).await;
            *intent = PlaybackIntent::Playing;
        }
        // UserStopped, Idle, Playing → no resume
        _ => {}
    }
}
```

`SkillOutcome.should_unpause_after` is removed. Skills no longer carry resume policy. The orchestrator decides based on what state was when `/listening/start` was handled.

**Why this is correct for every existing skill:**

- *`play_audio`, `play_live_radio`, `play_spotify` (now_playing.rs, bbc.rs, spotify.rs play path)*: they call `transition_to_playing(provider)` themselves before returning. By the time `end_listen` runs, intent is `Playing`. No resume needed. ✓
- *`playback_control` Stop/Pause*: explicit transition to `UserStopped`. `end_listen` does not resume. ✓
- *`weather_query`, `now_playing`, `add_to_shopping_list`*: do not touch playback. If we ducked from `Playing`, intent is `ListenDucked { Playing }` → `end_listen` resumes. ✓
- *`spotify_pause`, `stop_everything`*: same as `playback_control` Stop. Explicit `UserStopped`. ✓
- *`playback_control` Resume / `play_audio` on a previously stopped player*: explicit transition to `Playing` (replaces `UserStopped`). ✓

**Alternatives considered:**

- *Keep `should_unpause_after` and AND-it with intent*. Rejected: still requires every skill to think about resume policy. The whole point is to remove that burden.
- *Two flags per skill (stops_playback, starts_playback)*. Rejected: just moves the bug surface.

### D3. `/listening/cancel` is the primary recovery; watchdog is a backstop

`/listening/start` and `/listen` are not symmetric today — start always fires, listen sometimes never does. We need a definite end signal.

```
satellite                          orchestrator                 PlaybackIntent
─────────                          ────────────                 ──────────────
POST /listening/start ────────────▶ pause (duck)                Playing
                                    arm watchdog (20s)          → ListenDucked

  ┌─ no-speech bail ──────────────▶ POST /listening/cancel      ListenDucked → Playing
  │                                  cancel watchdog            (resume)
  │
  ├─ after-boop no-speech ────────▶ POST /listening/cancel      ListenDucked → Playing
  │
  └─ speech captured: POST /listen ─▶ run pipeline               (skills set intent)
                                      cancel watchdog
                                      end_listen()              (state-aware resume)

(satellite crash mid-listen, no cancel, no /listen)
                                    watchdog fires at 20s        ListenDucked → Playing
                                    end_listen()
```

**Cancel semantics:** `POST /listening/cancel` with no body. Returns `{}` on 200. Fire-and-forget from the satellite (short timeout, failures logged at WARN only — the satellite still loops). Idempotent — repeated cancels after the state has moved are no-ops.

**Watchdog value:** 20 s. Sized to comfortably outlast the slowest legitimate `/listen` (capture 4s + ASR 0.5s + LLM tool routing up to 10s on cold gemma + skill dispatch up to a few seconds for BBC tier-2/tier-3) without leaving a false-wake orphan for too long if the satellite crashes. Configurable via env var (`RADIOBOX_LISTEN_WATCHDOG_MS`, default 20000) so we can tune in deploy without a code change.

**Alternatives considered:**

- *Cancel only*. Rejected: doesn't handle satellite crashes between start and bail.
- *Watchdog only, no cancel*. Rejected: forces a tradeoff between fast recovery (3s, risks tripping legit listens) and reliable recovery (12s+, slow on every false wake).
- *Reuse `/listening/start` with a status field*. Rejected: muddies the semantics; HTTP endpoints should have one job.

### D4. Watchdog cancellation is keyed by a per-listen token

Each `/listening/start` mints a `listen_token: u64` (monotonic counter). Both `/listen` and `/listening/cancel` accept an optional `token` field; the orchestrator only acts on a watchdog firing whose token matches the current one. This prevents a stale watchdog from firing against a fresh listen window.

```rust
// Watchdog body
async fn watchdog(state: Arc<ServerState>, token: u64) {
    tokio::time::sleep(Duration::from_millis(state.config.listen_watchdog_ms)).await;
    let current = *state.current_listen_token.read().await;
    if current == Some(token) {
        tracing::warn!(token, "listen watchdog fired; treating as abandoned");
        end_listen(&state).await;
        *state.current_listen_token.write().await = None;
    }
}
```

Satellite passes the token through when it has one (it gets the token in the `/listening/start` response). For backwards-compatible rollout, the orchestrator tolerates `token: None` on cancel and treats it as "cancel whatever is current".

**Alternatives considered:**

- *Mutex on a `JoinHandle`*. Rejected: more complex than a counter+check, no real benefit.
- *Cancel watchdog from `/listen` and `/listening/cancel` directly via abort handle*. Considered viable; this is the implementation, but the counter check is the *invariant* that protects against races.

### D5. Provider lookup at resume time, not at duck time

When `end_listen` resumes from `ListenDucked`, it reads `current_provider` *at that moment*, not the provider captured when the duck happened. Rationale: if the user said "stop spotify and play radio 4" mid-listen (unlikely but possible), the user-stop transition wins; if the listen pipeline replaced the playing content, the new provider should be resumed. The orchestrator's `current_provider` is the source of truth for "what is playing right now", and `end_listen` defers to it.

In practice, `prior.provider` is informational (for logging) and the resume call is `attempt_implicit_unpause(state)` as today, just guarded by state.

## Risks / Trade-offs

- **[Risk] Satellite deploy skew during rollout.** Old satellite has no `/listening/cancel` endpoint; orchestrator added the watchdog. → **Mitigation:** the watchdog backstop covers exactly this case (false wakes still recover, just at 20s instead of <1s). Ship-order: orchestrator first is safe; satellite-then-orchestrator is also safe (cancel endpoint returns 404, satellite logs WARN, retries next time). Make `make deploy-pi` one shot to minimize the window.

- **[Risk] Watchdog fires during a legitimate slow turn.** If gemma is genuinely cold and the full pipeline takes >20s, the watchdog could resume while the user is still waiting for a response. → **Mitigation:** 20s is generous (median Mac Studio gemma cold ≈ 8s; even worst-case observed laptop cold ≈ 12s). Configurable via env if we hit it. Worst case: brief audible blip of resumed audio before the actual response lands; the response still plays correctly because `end_listen` only changes intent, not pipeline flow.

- **[Risk] State drift if the resolver or Spotify is touched out-of-band.** E.g. user picks up their phone and presses pause on the Spotify app while we think we're `Playing`. → **Mitigation:** Same risk we have today. `current_provider` already has this property. The state machine doesn't make it worse; an external pause makes our `end_listen` resume call a no-op or a re-pause. Not regressing.

- **[Risk] Removing `should_unpause_after` is a big in-tree refactor.** ~10 skill files, ~30 call sites. → **Mitigation:** mechanical change; the compiler enforces completeness. TDD: red on existing tests that assert the flag, update tests + production code together. The change is one PR.

- **[Trade-off] We deliberately don't model `Paused` as distinct from `UserStopped`.** A "pause" today and a "stop" today both transition to the same `UserStopped` state and require an explicit re-play. The distinction (resume-where-you-were vs start-over) is captured by the resolver / Spotify state itself, not by the orchestrator's intent. If the user says "resume", the existing `play_audio`-replay or `playback_control` Resume paths handle it.

- **[Trade-off] Watchdog backstop adds a `tokio::task::spawn` per listen window.** Cheap (microseconds, no allocation we don't already pay), but worth noting. Always cancelled on the happy path.

## Migration Plan

1. Land the orchestrator-side state machine first. Skills are updated to remove `should_unpause_after`. Watchdog is on. Cancel endpoint exists.

   **Decision update during implementation:** the `RADIOBOX_PLAYBACK_INTENT_ENABLED` kill-switch flag from the original plan was dropped. The state machine is pre-production (no deployed consumers yet — see the project's `feedback_no_backward_compat` convention), so the flag buys nothing that `git revert` doesn't already give us if we hit a regression. Keep the implementation flag-free.
2. Land the satellite-side `/listening/cancel` POST in the same change but as a separable commit, so we can deploy orchestrator first if needed.
3. `make deploy-utm` and run the existing wake-then-stop and wake-then-weather e2e scripts.
4. Add new regression tests: false-wake-no-speech, stop-then-weather, stop-then-misroute.
5. `make deploy-pi` once UTM is green for the new cases.
6. Optional rollback: revert the satellite commit only — orchestrator continues to work, watchdog handles the no-cancel case (slower recovery on false wake but no regression).
