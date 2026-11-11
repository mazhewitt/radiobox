## 1. Satellite

- [x] 1.1 Pure rules `decide_ack_retraction` and `quiets_pending_ack` in `turn_policy.py`
- [x] 1.2 Per-turn "ack fired" record with a playback-ended event, and a turn-scoped pending-ack cancel, in `ack.py`
- [x] 1.3 Silent no-route detection + `alsa`-only enactment in `dispatch.py` (cancel pending ack, or wait for the fired ack then retract, re-checking the epoch)
- [x] 1.4 pytest: policy table + enacted path (`tests/test_ack_retraction.py`), incl. ordering, mid-ack supersede, early-reply cancel, fixture mode
