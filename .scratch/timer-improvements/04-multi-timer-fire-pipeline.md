# Multi-timer fire pipeline: announce which timer fired, handle overlapping fires

Status: ready-for-human (re-triaged 2026-07-21) — open decisions remain (queue vs coalesce overlapping fires, stop-drains-queue, new-timer-while-ringing) and depends on 02 (TTS) + 03 (core service); 03's cap decision landed 2026-07-21 so this is next in the decision queue once 03 is implemented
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
