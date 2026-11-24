//! Unit tests for [`super`] (`conversation.rs`), split out so the production
//! file stays under the source-file size tripwire. Declared from
//! `conversation.rs` as a `#[path]` child module, so `super::*` reaches the
//! private items under test.
use super::*;

use std::path::PathBuf;

use crate::config::Config;

fn test_config() -> Arc<Config> {
    Arc::new(Config {
        resolver_url: "http://127.0.0.1:1".to_string(),
        tts_url: "http://127.0.0.1:1".to_string(),
        tts_timeout_secs: 5,
        timer_state_path: PathBuf::from("/tmp/radiobox-test-conversation.json"),
        satellite_url: "http://127.0.0.1:1".to_string(),
        asr_url: "http://127.0.0.1:8645".to_string(),
        asr_timeout_ms: 500,
        activations_dir: PathBuf::from("/tmp/radiobox-test-activations-conv"),
        activations_cap: 100,
        activations_max_wav_bytes: 400_000,
        wake_phrase_strip_regex: String::new(),
        preferences_path: PathBuf::from("/tmp/radiobox-test-preferences-conv.json"),
        skill_picker_weights_path: PathBuf::from("/tmp/radiobox-test-picker-weights-conv.json"),
        spotify_token_path: PathBuf::from("/tmp/radiobox-test-spotify-token-conv.json"),
        listen_watchdog_ms: 60_000,
        ..Config::test_default()
    })
}

fn make_window() -> Arc<Conversation> {
    let cfg = test_config();
    // `with_base_url` defaults `dry_run: false`, so the satellite client
    // would attempt a real TCP connection if any method were called. The
    // dead-port URL (`http://127.0.0.1:1` from `test_config`) is only safe
    // because no test in this file calls a chime path that would in turn
    // POST to the satellite (every relevant test either keeps
    // `chime.is_active = false` so `restore_chime_sink_if_active` early-
    // returns, or never reaches the chime branches at all). A new test
    // that sets `is_active = true` and exercises restore/silence will
    // hang ~5s on connect-refused — point a real `with_base_url` at an
    // in-process stub server instead.
    let sat_client = Arc::new(
        crate::satellite_client::SatelliteClient::with_base_url(cfg.satellite_url.clone())
            .expect("build satellite client"),
    );
    let chime = Arc::new(ChimeCoordinator::new(cfg, sat_client));
    // Long watchdog so it never fires during these tests.
    Conversation::new(chime, 60_000)
}

/// Bare-bones state harness for tests that exercise the state
/// machine without touching `attempt_implicit_unpause`. These tests
/// stay in the `ListenDucked`-doesn't-fire-resume cases so they
/// don't need a `ServerState`.
async fn run_intent_test<F, Fut>(f: F)
where
    F: FnOnce(Arc<Conversation>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    f(make_window()).await;
}

#[tokio::test]
async fn token_is_monotonic() {
    // We can't call `start` without a `ServerState`; instead poke
    // ConversationState directly the way `start` would, and assert the
    // counter monotonicity property.
    let lw = make_window();
    {
        let mut s = lw.state.lock().await;
        s.counter += 1;
        s.current = Some(s.counter);
        assert_eq!(s.counter, 1);
    }
    {
        let mut s = lw.state.lock().await;
        s.current = None;
        s.counter += 1;
        s.current = Some(s.counter);
        assert_eq!(s.counter, 2);
    }
}

#[tokio::test]
async fn complete_then_cancel_is_noop() {
    run_intent_test(|lw| async move {
        // Set up an active window in Idle (so end_listen_inner skips
        // the resume branch and stays purely in the state-machine).
        {
            let mut s = lw.state.lock().await;
            s.counter = 5;
            s.current = Some(5);
        }
        // Simulate `complete` clearing the window: the inner path
        // sees current=5, token=Some(5), claims and clears.
        {
            let mut s = lw.state.lock().await;
            assert_eq!(s.current, Some(5));
            s.current = None;
        }
        // Now `cancel(Some(5))` should be a no-op (current is None).
        {
            let s = lw.state.lock().await;
            let active = match (s.current, Some(5u64)) {
                (Some(c), Some(t)) => c == t,
                (Some(_), None) => true,
                (None, _) => false,
            };
            assert!(!active, "second end-of-listen call must be a no-op");
            // Verify nothing changes.
            let before = s.current;
            drop(s);
            let s = lw.state.lock().await;
            assert_eq!(s.current, before);
        }
    })
    .await;
}

#[tokio::test]
async fn cancel_then_stale_watchdog_is_noop() {
    // Open token 1, cancel it (clear), then a stale watchdog firing
    // for token 1 should see current=None and skip.
    run_intent_test(|lw| async move {
        {
            let mut s = lw.state.lock().await;
            s.counter = 1;
            s.current = Some(1);
            s.intent = PlaybackIntent::ListenDucked {
                prior: PriorState {
                    provider: Provider::Bbc,
                },
                token: 1,
            };
        }
        // Cancel-equivalent: clear via the inner check.
        {
            let mut s = lw.state.lock().await;
            let active = matches!((s.current, Some(1u64)), (Some(c), Some(t)) if c == t);
            assert!(active);
            s.current = None;
        }
        // Stale watchdog fires for token 1 — current is None → no-op.
        {
            let s = lw.state.lock().await;
            let still_active = s.current == Some(1);
            assert!(!still_active);
        }
    })
    .await;
}

#[tokio::test]
async fn note_provider_playing_during_listen_overrides_resume_target() {
    // When a skill records a provider as playing during a listen
    // window (ListenDucked), end-of-listen sees Playing and skips
    // the implicit-unpause — the just-dispatched skill's playback
    // stands.
    run_intent_test(|lw| async move {
        {
            let mut s = lw.state.lock().await;
            s.counter = 1;
            s.current = Some(1);
            s.intent = PlaybackIntent::ListenDucked {
                prior: PriorState {
                    provider: Provider::Bbc,
                },
                token: 1,
            };
        }
        lw.note_provider_playing(Provider::Spotify).await;
        // owes_resume check now sees Playing, not ListenDucked.
        {
            let s = lw.state.lock().await;
            let owes_resume = matches!(s.intent, PlaybackIntent::ListenDucked { .. });
            assert!(!owes_resume, "note_provider_playing must override the duck");
            assert!(matches!(s.intent, PlaybackIntent::Playing));
        }
    })
    .await;
}

#[tokio::test]
async fn note_user_stopped_during_listen_overrides_resume_target() {
    run_intent_test(|lw| async move {
        {
            let mut s = lw.state.lock().await;
            s.intent = PlaybackIntent::ListenDucked {
                prior: PriorState {
                    provider: Provider::Bbc,
                },
                token: 1,
            };
        }
        lw.note_user_stopped().await;
        let s = lw.state.lock().await;
        assert!(matches!(s.intent, PlaybackIntent::UserStopped));
    })
    .await;
}

#[tokio::test]
async fn restore_chime_if_ducked_clears_flag_even_when_not_active() {
    // Flag was set but the chime is not active (was silenced
    // mid-window). We must still clear the flag.
    let lw = make_window();
    lw.mark_chime_ducked().await;
    assert!(lw.state.lock().await.chime_ducked);
    // chime.is_active is false (we never fired).
    lw.restore_chime_if_ducked().await;
    assert!(!lw.state.lock().await.chime_ducked);
}

// Sanity check that the AtomicU64-replacement still gives unique
// tokens under concurrent access (smoke-tests the mutex model).
#[tokio::test]
async fn concurrent_start_yields_unique_tokens() {
    let lw = make_window();
    let mut handles = Vec::new();
    for _ in 0..16 {
        let lw = lw.clone();
        handles.push(tokio::spawn(async move {
            let mut s = lw.state.lock().await;
            s.counter += 1;
            s.counter
        }));
    }
    let mut seen = std::collections::HashSet::new();
    for h in handles {
        let t = h.await.unwrap();
        assert!(seen.insert(t), "duplicate token: {t}");
    }
    assert_eq!(seen.len(), 16);
    // Final counter equals number of mints. (Counter monotonicity is
    // now mutex-serialised, not `AtomicU64`-ordered — this smoke-tests
    // the mutex model.)
    assert_eq!(lw.state.lock().await.counter, 16);
}

/// Construction guard: a freshly constructed conversation has the
/// conversational fields inert (`pending == None`, `phase == Idle`,
/// epoch/session unminted). The follow-up window is only reached after
/// a skill opts in via `open_follow_up`; on construction it is closed.
#[tokio::test]
async fn conversational_fields_are_inert_on_construction() {
    let conv = make_window();
    let s = conv.state.lock().await;
    assert!(s.pending.is_none(), "pending must be None on construction");
    assert!(matches!(s.phase, Phase::Idle), "phase must start Idle");
    assert!(
        !matches!(s.phase, Phase::AwaitingFollowUp),
        "AwaitingFollowUp must not be reached without open_follow_up"
    );
    assert_eq!(s.epoch, 0, "epoch is dormant (0) until the epoch group");
    assert_eq!(s.id, SessionId(0), "session id is dormant (0) until minted");
    assert!(
        s.last_turn.is_none(),
        "last_turn is wired in the coalesce group"
    );
}

fn test_clarification() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::WhichStation,
        candidates: vec![
            Candidate {
                id: "radio4".to_string(),
                label: "Radio 4".to_string(),
            },
            Candidate {
                id: "radio6".to_string(),
                label: "Radio 6 Music".to_string(),
            },
        ],
        original_query: "the archers omnibus".to_string(),
        prompt_spoken: "I didn't find that — which station?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

/// Group 8.1 — the single setup point every routing/state test reuses.
/// Places a `Conversation` in `AwaitingFollowUp` with a caller-specified
/// `pending`, at a chosen `epoch`/`session` (minted by replaying
/// `begin_turn`), and a `deadline` (live or already-expired). Returns the
/// conversation ready for a follow-up reply.
async fn make_window_awaiting_followup(
    pending: Clarification,
    epoch: u64,
    deadline: Instant,
) -> Arc<Conversation> {
    let conv = make_window();
    // Mint a session by replaying begin_turn so epoch == session == epoch.
    for _ in 0..epoch {
        conv.begin_turn().await;
    }
    let opened = conv.open_follow_up(pending, deadline, epoch).await;
    assert!(
        opened,
        "builder should open the window (epoch matches live)"
    );
    conv
}

#[tokio::test]
async fn builder_places_conversation_in_awaiting_follow_up() {
    let live = Instant::now() + Duration::from_secs(30);
    let conv = make_window_awaiting_followup(test_clarification(), 3, live).await;
    assert!(conv.is_awaiting_follow_up().await);
    assert_eq!(conv.epoch().await, 3);
    assert_eq!(conv.session_id().await, SessionId(3));
    let pending = conv.pending().await.expect("pending populated");
    assert_eq!(pending.kind, ClarificationKind::WhichStation);
    assert_eq!(pending.candidates.len(), 2);
}

#[tokio::test]
async fn builder_supports_an_expired_deadline() {
    // 10.2: an already-expired deadline — the window is open in state but
    // the executor will treat it as window-closed.
    let expired = Instant::now() - Duration::from_secs(1);
    let conv = make_window_awaiting_followup(test_clarification(), 2, expired).await;
    let dl = conv.deadline().await.expect("deadline set");
    assert!(dl < Instant::now(), "deadline is in the past");
}

#[tokio::test]
async fn expired_window_with_a_dismiss_fallback_is_not_live() {
    // 4.6 / spec "Deadline expiry ignores the fallback": expiry is the
    // window-timer path — `live_follow_up` is the ONLY gate into
    // follow-up resolution, and it returns None on an expired deadline
    // without ever consulting `on_dismiss`, so the fallback cannot run.
    let mut c = test_clarification();
    c.on_dismiss = Some(radiobox_voice::skill::DismissFallback::RunCandidate {
        candidate: Candidate {
            id: "latest".into(),
            label: "Latest episode".into(),
        },
    });
    let expired = Instant::now() - Duration::from_secs(1);
    let conv = make_window_awaiting_followup(c, 2, expired).await;
    assert!(
        conv.live_follow_up().await.is_none(),
        "an expired window is not live, fallback or not"
    );
}

#[tokio::test]
async fn open_follow_up_sets_pending_and_phase_together() {
    let conv = make_window();
    assert!(!conv.is_awaiting_follow_up().await);
    let deadline = Instant::now() + Duration::from_secs(30);
    assert!(
        conv.open_follow_up(test_clarification(), deadline, 0).await,
        "unstamped epoch opens unconditionally"
    );

    // pending == Some ⇔ phase == AwaitingFollowUp
    let s = conv.state.lock().await;
    assert!(s.pending.is_some(), "pending populated");
    assert!(
        matches!(s.phase, Phase::AwaitingFollowUp),
        "phase reaches AwaitingFollowUp"
    );
    assert!(s.deadline.is_some(), "deadline armed");
    assert_eq!(s.pending.as_ref().unwrap().skill, "bbc");
}

#[tokio::test]
async fn open_follow_up_dropped_when_epoch_superseded() {
    // A barge-in advanced the live epoch while this turn was resolving;
    // the superseded turn must not re-open a window on the new session.
    let conv = make_window();
    let my_epoch = conv.begin_turn().await; // live epoch = my_epoch
    let _bargein = conv.begin_turn().await; // live epoch now my_epoch+1
    let deadline = Instant::now() + Duration::from_secs(30);
    let opened = conv
        .open_follow_up(test_clarification(), deadline, my_epoch)
        .await;
    assert!(!opened, "stale-epoch open is dropped");
    assert!(!conv.is_awaiting_follow_up().await, "no window opened");
    assert!(conv.pending().await.is_none());
}

#[tokio::test]
async fn close_follow_up_clears_pending_and_phase_atomically() {
    let conv = make_window();
    let deadline = Instant::now() + Duration::from_secs(30);
    conv.open_follow_up(test_clarification(), deadline, 0).await;
    assert!(conv.is_awaiting_follow_up().await);

    conv.close_follow_up().await;
    let s = conv.state.lock().await;
    assert!(s.pending.is_none(), "pending cleared");
    assert!(matches!(s.phase, Phase::Idle), "phase back to Idle");
    assert!(s.deadline.is_none(), "deadline cleared");
}

#[tokio::test]
async fn close_follow_up_is_idempotent() {
    let conv = make_window();
    conv.close_follow_up().await; // already closed — no panic, no change
    assert!(!conv.is_awaiting_follow_up().await);
    assert!(conv.pending().await.is_none());
}

#[tokio::test]
async fn superseding_wake_clears_open_follow_up() {
    // Barge-in: a fresh wake (begin_turn) over an outstanding question
    // abandons the follow-up — new conversation wins.
    let conv = make_window();
    let deadline = Instant::now() + Duration::from_secs(30);
    conv.open_follow_up(test_clarification(), deadline, 0).await;
    let before = conv.session_id().await;

    let new_epoch = conv.begin_turn().await;

    assert!(
        !conv.is_awaiting_follow_up().await,
        "barge-in clears the follow-up phase"
    );
    assert!(conv.pending().await.is_none(), "barge-in clears pending");
    assert!(conv.deadline().await.is_none(), "barge-in clears deadline");
    let after = conv.session_id().await;
    assert_ne!(before, after, "begin_turn mints a NEW session (barge-in)");
    assert_eq!(new_epoch, conv.epoch().await);
}

#[tokio::test]
async fn follow_up_turn_bumps_epoch_same_session_and_closes_window() {
    // class-2/class-3 resolution: run as a new turn in the SAME
    // conversation (epoch++, session unchanged), window closed.
    let conv = make_window();
    let base_epoch = conv.begin_turn().await; // mint a session
    let session = conv.session_id().await;
    conv.open_follow_up(
        test_clarification(),
        Instant::now() + Duration::from_secs(30),
        base_epoch,
    )
    .await;

    let new_epoch = conv.begin_follow_up_turn().await;

    assert_eq!(new_epoch, base_epoch + 1, "epoch bumped");
    assert_eq!(conv.session_id().await, session, "SAME session preserved");
    assert!(!conv.is_awaiting_follow_up().await, "window closed");
    assert!(conv.pending().await.is_none());
}

// ---- Coalesce guard (Group 5). Each test uses a UNIQUE epoch band so the
// process-global `EPOCH_PROMOTIONS` map can't collide across parallel
// tests. (Other tests in this binary that read `current_turn_epoch` —
// e.g. the satellite_client play_canned tests at epochs 1/7 — never WRITE
// a promotion, so the isolation only needs distinct WRITE keys here.) ----

#[tokio::test]
async fn failed_turn_also_clears_promotion() {
    let conv = make_window();
    conv.begin_resolving("set a timer", 161).await;
    assert!(conv.try_coalesce("set a timer", 162).await);
    // Promotion 161 -> 162 is live.
    let promoted = with_turn_epoch(async {
        set_turn_epoch(161);
        current_turn_epoch()
    })
    .await;
    assert_eq!(promoted, 162);
    // A FAILED outcome must clear the promotion just like Resolved (the
    // cleanup must not branch on the outcome variant).
    conv.mark_turn_outcome(161, TurnOutcome::Failed).await;
    let after = with_turn_epoch(async {
        set_turn_epoch(161);
        current_turn_epoch()
    })
    .await;
    assert_eq!(after, 161, "Failed turn clears the promotion too");
}

#[tokio::test]
async fn superseding_turn_prunes_abandoned_promotion() {
    // A coalesce sets promotion {171 -> 172}. If turn 171 is then
    // superseded by a different-utterance turn (begin_resolving for a new
    // turn overwriting the Resolving echo), the abandoned 171 promotion is
    // pruned so the map stays bounded.
    let conv = make_window();
    conv.begin_resolving("play radio four", 171).await;
    assert!(conv.try_coalesce("play radio four", 172).await);
    // A different utterance now supersedes turn 171.
    conv.begin_resolving("what's the weather", 173).await;
    let remapped = with_turn_epoch(async {
        set_turn_epoch(171);
        current_turn_epoch()
    })
    .await;
    assert_eq!(remapped, 171, "the superseded turn's promotion is pruned");
}

#[tokio::test]
async fn try_coalesce_false_with_no_prior_turn() {
    let conv = make_window();
    assert!(
        !conv.try_coalesce("play radio four", 110).await,
        "a fresh conversation has nothing to coalesce into"
    );
}

#[tokio::test]
async fn re_ask_of_resolving_turn_coalesces_and_promotes_epoch() {
    let conv = make_window();
    // Turn A (epoch 121) begins resolving.
    conv.begin_resolving("play radio four", 121).await;
    // A re-ask (epoch 122) with the same utterance coalesces.
    assert!(
        conv.try_coalesce("play radio four", 122).await,
        "a re-ask of a still-resolving turn must coalesce"
    );
    // Turn A's answer, dispatched under its own task-local epoch 121, is
    // transparently promoted to 122 so the gates let it through.
    let promoted = with_turn_epoch(async {
        set_turn_epoch(121);
        current_turn_epoch()
    })
    .await;
    assert_eq!(
        promoted, 122,
        "the in-flight answer is promoted to the re-ask epoch"
    );

    // Once turn A resolves, the promotion is cleared.
    conv.mark_turn_outcome(121, TurnOutcome::Resolved).await;
    let after = with_turn_epoch(async {
        set_turn_epoch(121);
        current_turn_epoch()
    })
    .await;
    assert_eq!(after, 121, "promotion is cleared when the turn finishes");
}

#[tokio::test]
async fn different_utterance_does_not_coalesce() {
    let conv = make_window();
    conv.begin_resolving("play radio four", 131).await;
    assert!(
        !conv.try_coalesce("what time is it", 132).await,
        "a different utterance supersedes rather than coalescing"
    );
}

#[tokio::test]
async fn finished_turn_does_not_coalesce() {
    let conv = make_window();
    conv.begin_resolving("play radio four", 141).await;
    conv.mark_turn_outcome(141, TurnOutcome::Resolved).await;
    assert!(
        !conv.try_coalesce("play radio four", 142).await,
        "a re-ask after the turn already answered must NOT coalesce"
    );
}

#[tokio::test]
async fn coalesce_matching_is_normalised() {
    let conv = make_window();
    conv.begin_resolving("Play  Radio   Four", 151).await;
    assert!(
        conv.try_coalesce("play radio four", 152).await,
        "case + whitespace differences must still coalesce (normalised match)"
    );
}

// --- listen watchdog defers to a live turn / live follow-up window ---

/// A `Conversation` with a SHORT watchdog plus a dry-run `ServerState`
/// so `start` can be driven for real. Intent stays `Idle`, so a firing
/// watchdog never reaches `attempt_implicit_unpause` — the observable
/// effects are `current()` and the follow-up fields only.
fn make_short_watchdog(watchdog_ms: u64) -> (Arc<Conversation>, Arc<ServerState>) {
    let cfg = test_config();
    let sat_client = Arc::new(
        crate::satellite_client::SatelliteClient::with_base_url(cfg.satellite_url.clone())
            .expect("build satellite client"),
    );
    let chime = Arc::new(ChimeCoordinator::new(cfg.clone(), sat_client));
    let conv = Conversation::new(chime, watchdog_ms);
    let state = ServerState::new((*cfg).clone()).expect("server state");
    (conv, state)
}

#[tokio::test]
async fn watchdog_defers_to_a_follow_up_window_opened_after_watchdog_ms() {
    // The bug: a slow list turn (cold LLM + long TTS) opened its
    // pick-from window AFTER watchdog_ms had elapsed since
    // /listening/start, and the watchdog then reaped the window 40 ms
    // later. The turn is `Resolving` for the whole of that processing,
    // and the window it opens is live under the same listen token —
    // neither is "abandonment".
    let (conv, state) = make_short_watchdog(100);
    let token = conv.start(&state).await;
    let epoch = conv.begin_turn().await;
    conv.begin_resolving("what other episodes are there", epoch)
        .await;
    // Processing outlives watchdog_ms by a wide margin.
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        conv.current().await,
        Some(token),
        "a Resolving turn must not be reaped while it is still computing"
    );
    let deadline = Instant::now() + Duration::from_millis(600);
    assert!(
        conv.open_follow_up(test_clarification(), deadline, epoch)
            .await
    );
    conv.mark_turn_outcome(epoch, TurnOutcome::Resolved).await;

    // Well past watchdog_ms (several watchdog periods) and still short
    // of the deadline: the window is still open under the held token.
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(
        conv.is_awaiting_follow_up().await,
        "window opened after watchdog_ms must survive until its deadline"
    );
    assert!(
        conv.live_follow_up().await.is_some(),
        "window must still be LIVE (pending + future deadline) past watchdog_ms"
    );
    assert_eq!(
        conv.current().await,
        Some(token),
        "listen token held across the window"
    );
}

#[tokio::test]
async fn watchdog_reaps_a_follow_up_window_after_its_deadline_plus_grace() {
    // Backstop preserved: with no closer at all (no satellite cancel,
    // no capture, no barge-in) the watchdog still ends the window once
    // the deadline + grace has passed, so a held duck cannot outlive it.
    let (conv, state) = make_short_watchdog(100);
    let token = conv.start(&state).await;
    let epoch = conv.begin_turn().await;
    let deadline = Instant::now() + Duration::from_millis(300);
    assert!(
        conv.open_follow_up(test_clarification(), deadline, epoch)
            .await
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        conv.is_awaiting_follow_up().await,
        "still inside the deadline"
    );
    assert_eq!(conv.current().await, Some(token));

    // Past deadline + WATCHDOG_WINDOW_GRACE + a generous margin.
    tokio::time::sleep(Duration::from_millis(300) + WATCHDOG_WINDOW_GRACE).await;
    assert!(
        !conv.is_awaiting_follow_up().await,
        "watchdog must close an abandoned window after deadline + grace"
    );
    assert_eq!(
        conv.current().await,
        None,
        "watchdog must end the listen window (token cleared) after deadline + grace"
    );
    assert!(conv.pending().await.is_none());
    assert!(conv.deadline().await.is_none());
}

/// The deferral BOUNDS, checked without sleeping: `watchdog_verdict` is
/// pure and takes `now`, so the `COALESCE_MAX_AGE` cutoff and the
/// `[WATCHDOG_MIN_RECHECK, watchdog_ms]` clamp on a resolving deferral are
/// pinned here. Dropping either would let a `/listen` that panicked
/// between `begin_resolving` and `mark_turn_outcome` hold the duck
/// indefinitely while every sleep-based test stayed green.
#[test]
fn watchdog_verdict_bounds_deferral_for_a_resolving_turn() {
    let t0 = Instant::now();
    let mut s = ConversationState::new();
    s.current = Some(1);
    s.last_turn = Some(TurnEcho {
        utterance: "what other episodes are there".to_string(),
        outcome: TurnOutcome::Resolving,
        epoch: 1,
        at: t0,
    });
    let wd = 20_000;
    assert_eq!(
        watchdog_verdict(&s, wd, t0 + Duration::from_secs(1)),
        WatchdogVerdict::DeferForResolving(Duration::from_millis(wd)),
        "a young Resolving echo defers by one watchdog period"
    );
    assert_eq!(
        watchdog_verdict(&s, wd, t0 + COALESCE_MAX_AGE - Duration::from_millis(10)),
        WatchdogVerdict::DeferForResolving(WATCHDOG_MIN_RECHECK),
        "the tail of the trust window is clamped up to the minimum recheck"
    );
    assert_eq!(
        watchdog_verdict(&s, wd, t0 + COALESCE_MAX_AGE),
        WatchdogVerdict::Fire,
        "a Resolving echo older than COALESCE_MAX_AGE is a dead turn, not a sign of life"
    );
    assert_eq!(
        watchdog_verdict(&s, wd, t0 + COALESCE_MAX_AGE + Duration::from_secs(60)),
        WatchdogVerdict::Fire
    );
    s.last_turn.as_mut().unwrap().outcome = TurnOutcome::Resolved;
    assert_eq!(
        watchdog_verdict(&s, wd, t0 + Duration::from_secs(1)),
        WatchdogVerdict::Fire,
        "a Resolved turn with no window is no longer a sign of life"
    );
}

#[test]
fn watchdog_verdict_defers_to_a_live_window_and_fires_after_it() {
    let t0 = Instant::now();
    let mut s = ConversationState::new();
    s.current = Some(1);
    s.deadline = Some(t0 + Duration::from_secs(5));
    s.phase = Phase::AwaitingFollowUp;
    assert_eq!(
        watchdog_verdict(&s, 20_000, t0 + Duration::from_secs(1)),
        WatchdogVerdict::DeferForWindow(Duration::from_secs(4) + WATCHDOG_WINDOW_GRACE),
        "a live window defers to its deadline plus grace"
    );
    assert_eq!(
        watchdog_verdict(&s, 20_000, t0 + Duration::from_secs(6)),
        WatchdogVerdict::Fire,
        "past the deadline with nothing else alive, the backstop fires"
    );
    // A live window wins over an old Resolving echo.
    s.last_turn = Some(TurnEcho {
        utterance: "x".to_string(),
        outcome: TurnOutcome::Resolving,
        epoch: 1,
        at: t0 - Duration::from_secs(60),
    });
    assert!(matches!(
        watchdog_verdict(&s, 20_000, t0 + Duration::from_secs(1)),
        WatchdogVerdict::DeferForWindow(_)
    ));
}

#[tokio::test]
async fn watchdog_defers_while_resolving_then_reaps_once_resolved_without_window() {
    let (conv, state) = make_short_watchdog(100);
    let token = conv.start(&state).await;
    let epoch = conv.begin_turn().await;
    conv.begin_resolving("play radio four", epoch).await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        conv.current().await,
        Some(token),
        "a turn still Resolving past watchdog_ms is a live turn, not an abandoned listen"
    );

    // Resolved with no window opened (and, in this test, no `complete`
    // — e.g. the reply path errored out before end-of-listen): the next
    // watchdog check reaps it.
    conv.mark_turn_outcome(epoch, TurnOutcome::Resolved).await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        conv.current().await,
        None,
        "once the turn has Resolved with no window, the watchdog must end the listen"
    );
}

// --- duck restore across follow-up close paths (reply, expiry, supersede) ---

/// A short-watchdog `Conversation` whose `ServerState` is live (not dry-run)
/// and points the resolver at a wiremock stub, so every `/unpause` the
/// end-of-listen sends is counted. Provider stays BBC (the default), so the
/// restore goes through the resolver rather than the Spotify client.
async fn make_counting_duck(
    watchdog_ms: u64,
) -> (Arc<Conversation>, Arc<ServerState>, wiremock::MockServer) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    // The body is never parsed for the count; a parse warning is harmless.
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let mut cfg = (*test_config()).clone();
    cfg.resolver_url = server.uri();
    cfg.dry_run = false;
    let cfg = Arc::new(cfg);
    let sat_client = Arc::new(
        crate::satellite_client::SatelliteClient::with_base_url(cfg.satellite_url.clone())
            .expect("build satellite client"),
    );
    let chime = Arc::new(ChimeCoordinator::new(cfg.clone(), sat_client));
    let conv = Conversation::new(chime, watchdog_ms);
    let state = ServerState::new((*cfg).clone()).expect("server state");
    (conv, state, server)
}

async fn unpause_count(server: &wiremock::MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/unpause")
        .count()
}

/// Poll (bounded, no fixed sleep) until `/unpause` has been seen `n` times
/// and the intent is `Playing`; returns the final (count, intent).
async fn await_restore(
    conv: &Arc<Conversation>,
    server: &wiremock::MockServer,
) -> (usize, PlaybackIntent) {
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if unpause_count(server).await >= 1
                && conv.intent().await == PlaybackIntent::Playing
                && conv.current().await.is_none()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    (unpause_count(server).await, conv.intent().await)
}

// spec: audio-duck-on-wake/duck-is-restored-once-when-the-follow-up-closes
#[tokio::test]
async fn duck_is_restored_once_when_the_follow_up_closes() {
    // (1) resolved reply closes the window.
    {
        let (conv, state, server) = make_counting_duck(60_000).await;
        conv.note_provider_playing(Provider::Bbc).await;
        let t = conv.start(&state).await;
        let epoch = conv.begin_turn().await;
        assert!(
            conv.open_follow_up(test_clarification(), Instant::now() + Duration::from_secs(30), epoch)
                .await
        );
        conv.complete(&state, Some(t)).await;
        let (n, intent) = await_restore(&conv, &server).await;
        assert_eq!(n, 1, "reply: exactly one restore");
        assert_eq!(intent, PlaybackIntent::Playing, "reply: playback level back");
        conv.cancel(&state, Some(t)).await; // late duplicate close
        assert_eq!(unpause_count(&server).await, 1, "reply: no second restore");
    }
    // (2) deadline expiry: the watchdog closes the window.
    {
        let (conv, state, server) = make_counting_duck(50).await;
        conv.note_provider_playing(Provider::Bbc).await;
        let t = conv.start(&state).await;
        let epoch = conv.begin_turn().await;
        assert!(
            conv.open_follow_up(test_clarification(), Instant::now() + Duration::from_millis(50), epoch)
                .await
        );
        let (n, intent) = await_restore(&conv, &server).await;
        assert_eq!(n, 1, "expiry: exactly one restore");
        assert_eq!(intent, PlaybackIntent::Playing, "expiry: playback level back");
        conv.complete(&state, Some(t)).await; // late close after the watchdog
        assert_eq!(unpause_count(&server).await, 1, "expiry: no second restore");
    }
    // (3) superseding wake: a second /listening/start takes over the window.
    {
        let (conv, state, server) = make_counting_duck(60_000).await;
        conv.note_provider_playing(Provider::Bbc).await;
        let first = conv.start(&state).await;
        let epoch = conv.begin_turn().await;
        assert!(
            conv.open_follow_up(test_clarification(), Instant::now() + Duration::from_secs(30), epoch)
                .await
        );
        let _ = conv.begin_turn().await;
        let second = conv.start(&state).await;
        assert_ne!(first, second);
        conv.complete(&state, Some(second)).await;
        let (n, intent) = await_restore(&conv, &server).await;
        assert_eq!(n, 1, "supersede: exactly one restore");
        assert_eq!(intent, PlaybackIntent::Playing, "supersede: playback level back");
        conv.complete(&state, Some(first)).await; // stale first-token closes
        conv.cancel(&state, Some(first)).await;
        assert_eq!(unpause_count(&server).await, 1, "supersede: no second restore");
        assert_eq!(conv.intent().await, PlaybackIntent::Playing);
    }
}

#[tokio::test]
async fn superseding_wake_keeps_a_play_dispatched_in_the_window() {
    let (conv, state, server) = make_counting_duck(60_000).await;
    conv.note_provider_playing(Provider::Bbc).await;
    let _first = conv.start(&state).await;
    let second = conv.start(&state).await;
    conv.note_provider_playing(Provider::Bbc).await;
    conv.complete(&state, Some(second)).await;
    assert_eq!(conv.intent().await, PlaybackIntent::Playing);
    assert_eq!(unpause_count(&server).await, 0, "the new play stands, no resume");
}

#[tokio::test]
async fn superseding_wake_keeps_user_stopped() {
    let (conv, state, server) = make_counting_duck(60_000).await;
    conv.note_provider_playing(Provider::Bbc).await;
    let _first = conv.start(&state).await;
    conv.note_user_stopped().await;
    let second = conv.start(&state).await;
    assert_eq!(conv.intent().await, PlaybackIntent::UserStopped);
    conv.complete(&state, Some(second)).await;
    assert_eq!(conv.intent().await, PlaybackIntent::UserStopped);
    assert_eq!(unpause_count(&server).await, 0, "a stop is never resumed");
}
