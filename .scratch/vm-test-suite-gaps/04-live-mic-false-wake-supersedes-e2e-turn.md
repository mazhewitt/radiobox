# A live false wake on the dev VM supersedes an e2e turn mid-test — episode-topic leg (b) reds for an environment reason

Status: needs-triage
Priority: low (one occurrence; the leg passed on an immediate re-run)
Reported: 2026-10-18
Reporter: Claude (VM gate for the A10 gate-nudge change, wake-warmup-boop-race/02)

## What happened

`make test-vm` (exit 2) failed in `deploy/satellite/tests/episode-topic-e2e.sh`
leg (b): `✗ no 'I found a few' window opened for 'world'`. The `/listen`
envelope was a correct 3-candidate `pick_from` (`topic_ask:true`), but
`tts.voice = "skipped_superseded"` and `expecting_followup` was absent. Run
alone straight afterwards, the script passed all three legs, and the resolver
integration leg after it passed 9/9.

VM logs (UTC):

```
14:49:55.679 orch  [listen] source=wakeword capture_ms=4000 wake_confidence=0.0   <- the test's fixture turn (epoch 13)
14:49:55.853 wake  wake detected model=hey_jarvis confidence=0.755             <- LIVE wake via the Fusion mic passthrough
14:49:55.890 orch  raw_transcript=play the more or less about world.
14:49:57.551 orch  tts.skipped_superseded turn_epoch=13                         <- the live wake's /listening/start took epoch 14
14:50:01.852 orch  [listen] wake_confidence=0.7552 ...                          <- the live turn: add_to_shopping_list -> 503 whatsapp_unreachable
```

## Why

Fusion passes the Mac microphone into the VM, and the VM's wakeword runs live
during `test-vm` (memory `radiobox-dev-vm-fusion-nat`). Any "hey jarvis"-like
sound near the laptop, including the stack's own playback through the Mac
speakers, starts a real turn. That new epoch supersedes whatever fixture turn
is in flight. It's working as designed, but the test can't tell the
difference.

## Fix candidates

- Have `test-vm` mute the VM's capture for the e2e legs (e.g. the
  `kitchen_mic` source volume to 0 via the pipewire container, restored on
  exit) so only fixture `/listen` posts create turns.
- Or have the e2e lib fail with a named cause ("a live wake superseded this
  turn") when `tts.voice == skipped_superseded`, so it isn't misread as a
  code regression.
