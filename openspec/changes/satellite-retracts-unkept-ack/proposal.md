## Why

A weak wake (below `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`) whose command matches no route gets a silent no-route reply, but if the satellite's deferred ack ("will do") already played, the user was promised an action that never comes (`.scratch/deferred-ack-then-silence/01`). The same promise is also made late if the silent reply beats the ack's 1.5 s grace timer: nothing cancels the ack, so "will do" plays after the turn has already ended in silence.

## What Changes

- The satellite records, per turn_id, that its deferred ack fired and when its playback ended.
- In `alsa` mode, when that turn's `/listen` reply is a silent no-route (`result.state == "no_speech"`, no `result.tts`) that arms no follow-up/re-prompt window:
  - ack still pending for this turn → cancel it locally (quiet path stays quiet);
  - ack fired → after it finishes, and unless a newer wake has superseded the turn, play the existing "I didn't catch that" cue and log `ack.retracted turn_id=<T>`.
- `fixture` mode is untouched, so the cue stays unreachable there.
- No HTTP contract change (`/cancel-ack` unchanged); the orchestrator's 0.80 silence gate is unchanged.

## Impact

- `satellite/src/turn_policy.py` (`decide_ack_retraction`, `quiets_pending_ack`), `ack.py`, `dispatch.py`, `canned.py` (docstring).
