## Context

Slice 9 shipped wake-word service code and Quadlets but only validated the fixture-mode round-trip on Lima vz (no audio HW). The architecture was deliberately written symmetric — same image, same env file, same Quadlet shape on hosts with and without `/dev/snd` — but the live-ALSA path has not actually been exercised end-to-end against a real microphone.

The UTM VM is the platform for that exercise. Empirical context: Homebrew's QEMU 11 (which Lima qemu uses) compiles `coreaudio` as play-only and ships no `pa`/`jack`/`sdl` backends, so it cannot deliver mic into the guest at all; Lima vz is null-audio by design. UTM uses its own QEMU integration with bidirectional CoreAudio passthrough — the only laptop-native path that produces a working `arecord` inside the guest. The VM is provisioned at `192.168.64.5` (Debian 13 trixie, arm64), and `deploy/utm/VM-REQUIREMENTS.md` is the standing host runbook.

Affected directories: `deploy/satellite/` (verifier probes only), `deploy/utm/` (new operator runbook), `sounds/` (fixture replacement). No expected changes to `crates/`, `resolver/`, or `satellite/`.

## Goals / Non-Goals

**Goals:**
- Run the existing six-Quadlet stack on UTM via `VM_PROVIDER=ssh` with no UTM-specific deploy code paths.
- Validate the live-ALSA wake loop end-to-end: laptop mic → wakeword → orchestrator `/listen` → resolver play → laptop speakers. Same for the spoken Piper confirmation.
- Replace the synthesized `sounds/wake-play-radio4.wav` with a real-voice capture from the UTM mic, and tighten verifier ZW4's confidence threshold accordingly.
- Measure wake-to-audio latency on real audio (companion to slice 8's ~2.9 s Piper measurement).
- Capture wake-reliability observations during BBC playback as empirical input for the slice-10 ReSpeaker XVF3800 AEC decision.
- Resolve OQ1 (default wake-word model) and OQ3 (does wakeword need `/health`) from the archived `wake-word-mic-loop` design empirically.

**Non-Goals:**
- New deploy code paths or UTM-specific scripts. The slice-9 conditional `/dev/snd` provisioning already handles the UTM case correctly.
- Adding UTM to CI. Lima vz remains the CI driver after this slice; UTM is the laptop hands-on driver.
- AEC, ducking, or speaker-suppression mitigations. We *capture* the reliability data here; the *fix* (XVF3800 hardware AEC) is slice 10.
- Pi-specific I2S, GPIO, or audio HAT setup. Slice 10.
- Touching `crates/` or `resolver/` code. If something demands a code change to make UTM work, that is a signal that the slice-9 architecture had a gap, and it should land as a small targeted change inside this slice rather than triggering a separate one.

## Decisions

### D1: Reuse `deploy/satellite/setup.sh` with `VM_PROVIDER=ssh`, no UTM-specific deploy script

Slice 9 deliberately built the conditional `/dev/snd` detection into `deploy/satellite/provision-guest.sh` so any guest with a real ALSA card gets the hardware-capable Quadlet variant automatically. UTM is exactly that case. The right call is to invoke the existing setup pipeline against `VM_HOST=192.168.64.5 VM_USER=<guest-login>` — and if the provisioner does the right thing, no script needs to know about UTM.

**Alternatives considered:**
- *A dedicated `deploy/utm/setup.sh` wrapper.* Rejected — it would either be a one-line passthrough (pointless) or carry a divergent codepath (drift risk). The point of slice 9's symmetric architecture was to avoid this exact branching.
- *Lima qemu instead of UTM.* Rejected on empirical grounds (slice-9 narrowing). Homebrew's QEMU has no input-capable audio backend.

### D2: Operator runbook lives at `deploy/utm/README.md`, separate from `VM-REQUIREMENTS.md`

`deploy/utm/VM-REQUIREMENTS.md` is the heavy doc — UTM settings, macOS TCC, `audio` group, networking, validation criteria. The operator runbook adds the *order of operations* on top: provision the VM per VM-REQUIREMENTS.md → run setup.sh from the laptop → flip wakeword to live ALSA → run live validation. Two docs, two purposes; one has prerequisites, one has the recipe.

### D3: Real-voice fixture replaces the synthesized fixture in-place

Slice 9 used a synthesized "Hey Radiobox, play Radio 4" WAV with a tightened confidence threshold (0.05) so OpenWakeWord would fire on it at all. With a real laptop mic available, capture an in-room real-voice utterance from the UTM guest's `arecord` and commit it as the same path (`sounds/wake-play-radio4.wav`). This keeps verifier ZW4 path-stable while the underlying detection threshold rises toward production reality (target: ≥ 0.5, matched against what real voice actually scores in OpenWakeWord).

**Alternatives considered:**
- *Keep both fixtures and select one via env var.* Rejected as overengineering — the synthesized fixture exists only because no real one was available; once we have one, the synthesized one has no second use.
- *Record the fixture on Pi hardware in slice 10 instead.* Rejected — the fixture is for fixture-mode CI on Lima vz, not for hardware validation. It just needs to be a real human voice; UTM is sufficient and unblocks slice-10 work that depends on production-realistic ZW4 thresholds.

### D4: Latency measurement is wall-clock, end-to-end, recorded in slice notes (not as a spec requirement)

The number we want is "user-perceived seconds from finishing 'play Radio 4' to first audible Radio 4 audio." This is one wall-clock measurement on real hardware, paired with slice 8's ~2.9 s Piper-only number. It informs the slice-10 evaluation of whether the loop "feels right"; it does not justify a spec-level latency requirement (those are dangerous to write before we have many measurements).

Recorded in `TODO.md` (slice 9.5 delivered notes) and the change archive.

### D5: Wake-reliability observations during playback are captured as notes, not spec changes

When laptop speakers play the BBC stream and Piper confirmations through the same physical room as the laptop mic, the wake word will sometimes re-trigger on speaker output. This is *exactly* the observation we want — it's the data that justifies hardware AEC (XVF3800) in slice 10. The slice's job is to *record* the observation (frequency, conditions, examples) and feed it forward, not to mitigate it.

If observations turn out to be benign (e.g. the laptop's speakers are too quiet to re-trigger from across the room), the XVF3800 decision can still be revisited; the unit is ordered but not yet committed to a specific role.

## Risks / Trade-offs

- **macOS TCC denial is silent.** If macOS denies UTM mic access, the guest's capture card still enumerates and `arecord -l` lists it, but real voice never triggers wake. Symptom: fixture mode works, live mode doesn't. Mitigation: live validation script must assert that *fixture-mode-only* working is treated as a failure, and the runbook calls out checking System Settings → Privacy & Security → Microphone first.
- **Self-wake from Piper confirmation.** Piper says "playing Radio 4" through the laptop speakers, the laptop mic hears it, OpenWakeWord re-fires. This is expected and is part of the data we want. Mitigation: capture it as an observation, not as a bug — the fix is hardware AEC in slice 10, not a confidence-threshold bump that masks the issue.
- **Real-voice fixture varies by speaker.** A WAV recorded by one operator may detect at a different confidence than another voice. Mitigation: pick a confidence threshold that's a clear floor on the recorded voice (e.g. observed score minus a margin), and document the recording context (speaker, distance, mic gain) alongside the fixture so future re-recordings are reproducible. Don't optimise for a single specific score.
- **NordVPN UK exit selection still flaky.** Some UK exits are partially BBC-blocked. Same problem as Lima qemu validation. Mitigation: `nordvpn connect uk` rotation, documented in the runbook. Not slice-9.5-specific.
- **Slice-9 conditional Quadlet emission could have a UTM-specific gap.** The provisioner's `/dev/snd` detection was tested on Lima qemu (with audio shim) and Lima vz (without). UTM has not been exercised. Mitigation: include a smoke-test task that asserts the emitted Quadlet on UTM contains `AddDevice=/dev/snd` + `GroupAdd=audio`; if it doesn't, fix the provisioner inside this slice rather than working around it manually.

## Migration Plan

This is a deploy/integration slice — there is no legacy state to migrate. Order of operations:

1. UTM VM is provisioned per `deploy/utm/VM-REQUIREMENTS.md` (already done — `192.168.64.5`).
2. From the laptop, run `VM_PROVIDER=ssh VM_HOST=192.168.64.5 VM_USER=<guest> deploy/satellite/setup.sh`.
3. Switch wakeword to live ALSA via `/etc/radiobox/wakeword.env` and restart the unit.
4. Run live validation; record latency, fixture, reliability observations.
5. Commit the new fixture and tightened verifier threshold; archive the change.

**Rollback:** None required — UTM is a parallel laptop driver, not a replacement for Lima vz CI. If anything breaks, the prior slice-9 fixture-mode round-trip on Lima vz still works unchanged.

## Open Questions

These resolve empirically during the slice and feed forward:

- **OQ1: default wake-word model.** Slice-9 design left the model choice unforced. UTM with real voice is the first place where model trade-offs (size, latency, false-trigger rate) matter. Decision recorded in archive notes.
- **OQ3: does wakeword need a `/health` endpoint?** The slice-9 design noted this was unforced because fixture mode made the Quadlet liveness sufficient signal. Live mode in a long-running room may surface a need for an in-process liveness probe (e.g. "capture loop is open and reading"). Decide based on whether the slice's reliability observations include silent-failure modes that systemd liveness wouldn't catch.
- **AEC strategy for slice 10.** Concretely: does the XVF3800 do the work, or do we need software ducking on top? Answered by the playback-self-wake observations.
