# A live false wake on the dev VM supersedes an e2e turn mid-test — episode-topic leg (b) reds for an environment reason

Status: ready-for-agent (refined 2026-11-11, Maz — **A + B: mute the VM capture source for the e2e block (trap-restored, asserted) + name the supersede cause in `_e2e_lib.sh`; no auto-retry**; see "## Refined 2026-11-11") — was: needs-triage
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

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **A: mute the VM's capture source for the e2e block only.** The mute is restored by `trap`,
  and the restore is asserted.
- **B: name the cause.** `_e2e_lib.sh` fails with "a live wake superseded this turn
  (environment, not code)".
- **No automatic re-run.** With the mic muted a retry shouldn't be needed, and a retry could
  hide a real supersede bug.

### Facts checked 2026-11-11

- The VM now runs on the Studio. The Studio's default input is a **Plantronics Savi headset**,
  which Fusion passes through, so live wakes are still possible.
- In the VM, the wakeword's input is the PipeWire source **`kitchen_mic`** in the
  `radiobox-pipewire` container:

  ```
  sudo podman exec radiobox-pipewire wpctl status
  →  34. kitchen_mic (local ALSA hw:0,0) [vol: 1.00]
  ```

  The node id is not stable, so resolve it by name every time.
- Every e2e leg posts its own WAV to `/listen` (`deploy/satellite/tests/_e2e_lib.sh:62`,
  `listen()`). The wakeword legs run in fixture mode. No e2e leg should need the live mic;
  confirm this while implementing.
- The e2e stage is one block in `deploy/test-all.sh` (~226–280, "Developer-managed VM full e2e
  stage"). `skipped_superseded` appears nowhere under `deploy/satellite/tests/`.
- `run_remote` / `run_remote_root` come from `deploy/lib/remote.sh`.

### Unit 1: mute the capture source for the e2e stage (A)

1. Add helpers, e.g. `capture_mute` / `capture_unmute` / `capture_is_muted` in
   `deploy/lib/` or `_e2e_lib.sh`. They run `wpctl` inside `radiobox-pipewire` on the VM and
   resolve `kitchen_mic`'s id by name.
2. In `deploy/test-all.sh`:
   - mute just before the e2e block;
   - set `trap capture_unmute EXIT` covering the block (combined with any existing trap,
     not replacing it);
   - after the block, unmute and **assert** the source is unmuted. A failed restore is a loud
     `✗ VM capture left muted`, not a warning.
3. **Prove the mute reaches the wakeword.** With `kitchen_mic` muted, the wakeword's capture
   level must read silence. Use whichever probe is cheapest: the health capture peak, the
   wakeword's level log, or a few seconds of `pw-record` from the source. If PipeWire mute
   doesn't silence the wakeword stream, set the source volume to 0 instead, keeping the same
   restore and assert. Record which one worked in Comments.
4. **Guard against a VM left deaf**, the same family as `02`: `verify`, or the health check,
   reports a muted `kitchen_mic` on the VM as a named failure, `capture source muted`.
5. Confirm that no check inside the e2e block reads the live mic level. If one does, keep it
   outside the muted window.

### Unit 2: name the supersede cause (B)

- In `_e2e_lib.sh`, add one shared assertion that every leg's envelope check passes through.
  When `tts.voice == "skipped_superseded"`, it fails with
  `✗ a live wake superseded this turn (environment, not code): <leg>`, and does this
  **before** the leg's own expectation message.
- Tests:
  - a shell-level test feeding a canned superseded envelope must print the named cause and
    exit non-zero;
  - a normal envelope passes through unchanged.

  Put them next to any existing `_e2e_lib.sh` tests, otherwise under `scripts/tests/`.
- Mutation check: removing the `skipped_superseded` branch must red the test.

### Acceptance

- `make test-all` on the Studio is green.
- While the e2e stage runs, `wpctl status` on the VM shows `kitchen_mic` muted. Afterwards it is
  unmuted, also after a forced mid-stage failure (`kill` one leg).
- Saying "hey jarvis" into the headset during the e2e stage starts no turn: there is no
  `wake detected` line in the VM's wakeword log for that window.
