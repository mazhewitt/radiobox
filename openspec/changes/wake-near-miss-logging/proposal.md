## Why

A wake attempt that the detector scores below the fire threshold leaves no
span and no clip, so failed wakes are invisible in day-to-day logs. The
family-voice investigation (`.scratch/family-voice-recognition-gap/01`,
Finding 3) suspects higher voices sometimes never fire the detector at all,
and today only a recording session can measure that. Plan A item 3 asks for
near-miss logging so those attempts show up in Loki.

## What Changes

- The satellite tracks *near-miss episodes*: a contiguous run of detector
  frames scoring at or above `RADIOBOX_WAKE_NEAR_MISS_FLOOR` (default 0.2)
  that never reaches the fire threshold (`confidence`).
- When such an episode ends, the satellite emits one `wake.near_miss`
  `radiobox.span/v1` span carrying `wake_confidence` (the episode's peak,
  4 dp) and `fire_threshold`. At most one is emitted per
  `RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S` (default 30 s), counted in detector
  frames. Floor `0` turns it off.
- The span is turn-less: `turn_id` is `""`. It never gets a fresh UUID,
  because turn-audit would count every near-miss as an orphan turn_id.
- No clip, no verifier call, no cue, no `/listening/start`, no capture and no
  dispatch. Detection, verifier, capture and boop behaviour are unchanged.
- `latency-observability`'s span schema is amended to allow `turn_id: ""` on
  turn-less satellite spans that a capability requirement names as such.
  `wake.near_miss` is the only one.
- Knobs are plumbed through `config.py`, Ansible `group_vars/all.yml` and
  `wakeword.env.j2`, like the neighbouring `RADIOBOX_WAKE_*` knobs.

## Risk

- Log volume is bounded by the rate limit: at most 2,880 lines a day.
- Rollback: set `RADIOBOX_WAKE_NEAR_MISS_FLOOR=0`, or revert the commit.
