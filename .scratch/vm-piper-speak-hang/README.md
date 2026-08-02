# Dev-VM Piper /speak hangs indefinitely (Z7 probe red, blocks test-all)

Status: ready-for-agent (triaged 2026-08-01 — diagnose, see decision below).
Supersedes the older duplicate `.scratch/piper-speak-hang-dev-vm.md` (deleted 2026-08-02 in the scratch cleanup; this file is now the only record)
(2026-07-12), which described the same failure before it was known to be
intermittent.
Reported: 2026-07-26
Reporter: agent (found while running `make test-all` for the voice-help change — pre-existing, nothing was deployed in that session)

`make test-all` fails verify probe **Z7** (Piper /speak smoke) on
radiobox-vm. Symptoms gathered 2026-07-26 ~19:45–20:15 BST:

- `radiobox-piper.service` active, container "Up 36 hours (healthy)",
  `radiobox-tts` listening on 127.0.0.1:8091.
- `POST /speak {"text":"test"}` accepts the TCP connection then never
  responds — curl times out at 10 s / 30 s / 60 s (`000`).
- **Restarting radiobox-piper did NOT fix it** — service logs "TTS
  service listening on 127.0.0.1:8091" and /speak still hangs 30 s+.
  So this is not just the stale-PipeWire-socket theory (piper was 36 h
  old vs pipewire container 23 h, but a fresh piper still hangs).
- PipeWire container looks healthy: `pw-cli info 0` answers, 194
  objects, sinks present (`kitchen` ALSA hw:0,0, `living_room` FIFO).
- Second `wpctl status` Sinks block (video?) is empty — probably normal.

Next diagnosis steps: exercise `pw-play` directly inside the piper
container against a known WAV to split synthesis-hang vs playback-hang;
strace the radiobox-tts process during a hanging /speak; check whether
`/speak` with an output-suppressing flag (if any) returns, to isolate
the pw-play transport.

## Update 2026-07-27: now INTERMITTENT, not wedged

Re-tested ~19:00 CEST: short /speak 200 in 0.75 s; three back-to-back
long-text speaks gave 200 (8.0 s), 200 (8.3 s), then a hang past the
25 s client timeout — and the service answered 0.75 s again right after
(no stuck pw-play/piper processes in the container). So the failure is
an occasional per-request stall (PipeWire sink stall under consecutive
plays?) rather than yesterday's permanent wedge; a single-smoke Z7
probe will usually pass. Repro handle: loop long-text /speak
back-to-back; roughly 1-in-3 stalled in this sample.

Also seen in the same verify run: `radiobox-whatsapp` unit dormant
because the paired-check ExecCondition exits 1 — the dev-VM bridge is
**unpaired** (known logout condition, see memory/whatsapp-bridge
notes + `.scratch/whatsapp-bridge-stability/`). Re-pairing needs a
phone, so a human step; verify.yml treats dormant-unpaired as FAIL.

Both failures pre-date and are independent of the voice-help change,
but they keep `make test-all` red, which blocks that change's task 4.3.

## Decision (mazda, 2026-08-01)

**Diagnose it — do not paper over Z7.** Run the sketch already in this issue:
`pw-play` inside the piper container against a known WAV to split a
synthesis-stall from a playback-stall, then `strace` the `radiobox-tts` process
during a hang. The 2026-07-27 repro handle (loop long-text `/speak`
back-to-back, ~1-in-3 stalled) is the expensive half of most bugs and it
already exists — use it.

Rationale for not just relaxing the probe: the Pi runs the same piper +
PipeWire container shape. A sink stall under consecutive plays would present in
prod as a turn that routes and composes correctly and then says nothing —
precisely the shape [[../voice-help/05-tts-timeout-and-error-taxonomy]] hit on
the Pi. Making Z7 tolerant would remove the one surface where this is currently
visible, and the prod symptom is one a household reports only vaguely.

Sequencing note: 05's taxonomy split (timeout ≠ unreachable) is worth landing
first — it makes a stall self-identifying in the logs instead of masquerading
as `tts_unreachable`, which is exactly what misled the first pass at this bug.
