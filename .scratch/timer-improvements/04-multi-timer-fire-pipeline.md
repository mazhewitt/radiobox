# Multi-timer fire pipeline: announce which timer fired, handle overlapping fires

Status: code landed 2026-11-11, live two-timer Pi validation outstanding (task 1.8 gates done: deploy-vm + make test-all EXIT=0 on the Studio 2026-11-11) — was: ready-for-agent (refined 2026-11-11, Maz — **queue overlapping fires; "stop" silences only the current ring; chime + spoken duration only for timers that coexisted with another; OpenSpec change, red-first on the live two-timer bug**; see "## Refined 2026-11-11") — was: ready-for-human — **no longer waits for 02** (2026-11-11, Maz: announcements use whatever engine is behind the confirmation seam, Piper today); 03 is DONE. Blocked only on its own decisions (overlap policy, stop-drains-queue) — next in the refinement queue — was: ready-for-human (re-triaged 2026-07-21) — open decisions remain (queue vs coalesce overlapping fires, stop-drains-queue, new-timer-while-ringing) and depends on 02 (TTS) + 03 (core service); 03's cap decision landed 2026-07-21 so this is next in the decision queue once 03 is implemented
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

Part 2 of 3 of multi-timer. Depends on:
- [02-better-tts-readiness](02-better-tts-readiness.md) — announcing a
  *label* ("your pasta timer is done") is live TTS, not enumerable canned
- [03-multi-timer-core-service](03-multi-timer-core-service.md) — timer
  identity/labels must exist

## Current state — timer identity is thrown away at fire time

- `server.rs:609-618`: the fire loop receives `TimerFireEvent` (which
  carries the full `Timer`) and calls `chime.fire()` — the event's timer
  is only *logged*. Nothing audible distinguishes which timer fired.
- `ChimeCoordinator` (`src/chime.rs`) is a single `AtomicBool`
  (`is_active`) whose second-fire policy is **ignore with a warn**
  (chime.rs:84-91). With two timers firing near-simultaneously, the
  second chime is silently swallowed and neither is announced.
- The chime task's satellite `/chime/start` call blocks up to 70 s
  (`satellite_client.rs` CHIME_START_TIMEOUT), i.e. one fire can occupy
  the coordinator for the full 60 s auto-silence window while another
  timer expires behind it.

## Changes

1. Introduce a fire pipeline (owns what `ChimeCoordinator` does today,
   plus announcement): **duck → chime → speak label → restore**, per fire
   event. The announcement goes through `dispatch_confirmation` /
   the TTS seam (which is why 02 lands first); unlabelled single timer
   keeps today's chime-only behaviour (or a generic "your timer is done").
2. Replace the `AtomicBool` with "which timer(s) are ringing" state.
   The bare-`stop`-silences-chime override
   (`chime.is_active()` checks in `skills/timer.rs:357` and the listen
   path) keys off "any ringing", unchanged semantics.
3. Overlapping-fire policy — decide and spec one of:
   - **queue**: second fire waits for the first chime to end/be silenced,
     then rings + announces (recommended: nothing is lost, kitchen-scale)
   - **coalesce**: one chime, announcement names both timers
   Silently dropping (today's behaviour) stops being acceptable once
   multiple timers exist.
4. Wire the fire loop in `server.rs` to pass the `TimerFireEvent` through
   (it already has everything needed — the plumbing exists, the data is
   just dropped on the floor).

## Test surface

- Extend the chime.rs stub-satellite/stub-resolver test pattern: fire two
  timers 1 s apart → both chimes eventually play (or one coalesced
  announcement, per the chosen policy); assert duck/restore pairing stays
  balanced.
- Announcement dispatch: fire a labelled timer → stub TTS/`/play-canned`
  receives the label phrase after the chime.
- "stop" during ring with a second timer queued: silences the current
  ring; decide + test whether it drains the queue.

## Notes

- `execute_cancel_timer` (`skills/timer.rs:353-372`) conflates "cancel
  the timer" with "silence the ringing chime" — with named timers,
  cancelling timer A must not silence timer B's ring. The which-is-ringing
  state from change 2 resolves this.
- Setting a *new* timer while a chime rings currently leaves the chime
  ringing (see issue 06) — decide alongside the overlap policy.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Why this is a live bug, not future work

Voice "set a timer" already **adds** timers. `TimerService::set` adds rather than replaces
(`crates/radiobox-orchestrator/src/timer/service.rs:359`), with `MAX_TIMERS = 4` (:164). The
voice surface passes no label (`skills/timer.rs` ~384, `set(dur, None)`). But:
- `ChimeCoordinator::fire` ignores a fire while a chime is active, logging only "chime fire
  requested but a chime is already active; ignoring" (`chime.rs` ~84-91);
- the fire loop (`server.rs:868-878`) logs `timer_id` and drops it.

So two overlapping unlabelled timers today means the second never rings.

### Decisions (Maz, all as recommended)

1. **Overlap: queue.** A fire that arrives while another timer is ringing waits. When the
   current ring is silenced or auto-ends, the next queued fire rings and announces. Fires are
   never dropped.
2. **"Stop" silences the current ring only.** The next queued fire then rings straight away.
   Saying "stop" twice silences both. Nothing drains the queue.
3. **The announcement is a chime, then "your N-minute timer is done"**, using the label instead
   of the duration once 05 adds labels. This applies **only to timers that coexisted with
   another timer** at some point while pending: the timer carries a `coexisted` flag, set when
   a second timer is added while it is pending, on both timers. A lone timer keeps today's
   chime-only behaviour.

   Phrase the duration with the existing duration formatting used by the set acks (e.g.
   "10-minute", "1-hour-30-minute" → reuse whatever `ack_for_set` says). Speech goes through the
   confirmation seam (`dispatch_confirmation` in `confirmation.rs`). Canned isn't possible for
   arbitrary durations, so this is live TTS.
- Already decided and shipped, so don't reopen it: **setting a new timer while one rings
  silences the ring** (`openspec/changes/archive/2026-09-28-start-timer-silences-chime`). With a
  queue, that silences the current ring only, consistent with decision 2.

### Unit 1 — OpenSpec change `multi-timer-fire-pipeline`, then implement

- **Spec delta on `openspec/specs/voice-timers/spec.md`**, with ADDED requirements:
  - overlapping fires queue and none is dropped;
  - stop silences only the current ring;
  - a coexisting timer announces its duration (or label) after the chime;
  - cancelling timer A never silences timer B's ring.

  If a current requirement says a second fire is ignored, MODIFY it, and diff
  `openspec/specs/` after archiving (memory `openspec-archive-cli-regresses-prose`).
- **Implementation**, following "Changes" 1, 2 and 4 above:
  - pass `TimerFireEvent` through the fire loop;
  - replace the `AtomicBool` with ringing state plus a FIFO queue of fired timers;
  - the per-fire pipeline is duck → chime → (announce if `coexisted`) → restore.

  `is_active()` callers keep their "anything ringing" meaning:
  - `skills/timer.rs:378` and `:432`;
  - the listen path, `http/listening.rs` ~30.

  Duck/restore stay balanced across queued fires: one duck for the whole queued run, or a
  balanced pair per fire, whichever the tests prove balanced.
- **Cancel vs silence:** `execute_cancel_timer` must silence only if the cancelled timer is the
  one ringing (the issue's Notes).
- **Tests, red first, using the existing chime.rs stub-satellite/stub-resolver pattern:**
  1. **Two timers fire 1 s apart → both ring, in order.** This must be red on today's code.
  2. "Stop" during ring 1 with ring 2 queued → ring 2 rings next. A second "stop" → silence, and
     the queue is empty.
  3. Two coexisting timers → each announcement carries its own duration phrase after its chime.
     A lone timer → no announcement (the stub TTS receives nothing).
  4. Cancel timer B while A rings → A keeps ringing.
  5. Starting a new timer while A rings with B queued → A is silenced and B rings (decision 2).
  6. Duck/restore are balanced after every scenario above.
  - Mutation checks: dropping the queue push (fires ignored again) reds test 1; ignoring
    `coexisted` reds test 3.
- **Gate:** `make test-local`, then `make test-all`. Add a VM e2e only if the fire path is
  reachable there cheaply, e.g. two `/say` timers of 5 s and 7 s.

### Human check after the Pi deploy

"Set a 1-minute timer", then "set a 2-minute timer". At 1 min you hear a chime, then "your
1-minute timer is done". Say "stop". At 2 min you hear a chime, then "your 2-minute timer is
done". Repeat with timers 10 s apart and don't say "stop": the second rings after the first
auto-ends, not never.

## Comments

### 2026-11-11 (scratch-loop, opus-implementer + adversarial-critic)

Landed the OpenSpec change `multi-timer-fire-pipeline` and the queued fire pipeline (queue, `coexisted` flag, cancel silencing only the ringing timer, `silence_all` for stop everything). All four critic findings fixed red-first, each with a mutation check turning its test red. `make test-local` EXIT=0. `make test-all` NOT run (needs the Fusion VM on the Studio plus dev ASR); task 1.8 in tasks.md stays unticked.

1. Wake during a ring (major): `ChimeCoordinator` listen hold (`hold_for_listen`, `release_listen_hold`, `listen_held`). `/listening/start` takes it when `chime.is_active()`; `Conversation::complete`/`cancel` release it after the command runs (`restore_chime_if_ducked`). While held, neither the announcement nor the next ring starts. Backstop releases after `listen_watchdog_ms`. "stop" silences only A; B rings after the listen resolves.
2. Announcement over start/cancel ack (major): DECISION NEEDING CONFIRMATION: a ring the user silenced (stop, start timer, cancel, stop everything) does not announce; only a ring ending by itself (WAV end or 60 s auto-silence) announces. Delta spec updated with new scenarios.
3. Fire-loop wiring untested (major): new `tests/timer_fire_boot_wiring.rs` boots real `run_server` with two past-due timers; asserts chime, speak, chime, speak on a Piper stub.
4. Detached worker could wedge (major): each ring and the announcer run in their own spawned task; worker catches `JoinError`; mutex recovers from poisoning.

Tests added: chime::tests::silenced_coexisted_ring_does_not_announce, wake_during_ring_holds_queue_until_listen_resolves, released_hold_announces_unsilenced_ring_then_rings_next, listen_hold_expires_after_watchdog, announcer_panic_does_not_wedge_the_pipeline; http_say_timer::wake_during_ring_holds_fire_queue_until_listen_resolves, say_start_timer_while_coexisted_ring_rings_does_not_announce; timer_fire_boot_wiring::run_server_rings_and_announces_each_coexisting_timer.

Mutations (8 in diff, all red): server.rs back to fire(); set_announcer removed; silenced-skip removed (chime + HTTP tests); hold_for_listen no-op; hold call removed from listening.rs; release removed from conversation.rs; announcer without spawn; watchdog bound 1 h; hold wait before announce removed.

Rebutted: "inert test second_fire_while_active_is_ignored" does not exist by design; replaced red-first by chime::tests::overlapping_fires_queue_and_both_ring_in_order (chime_tests.rs:466), which goes red when the queue push is dropped.

Deferred: task 1.8 (test-all), Pi live validation, archive of the OpenSpec change. Nothing under openspec/specs/ edited.
