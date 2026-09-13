# Dev-VM Piper /speak hangs indefinitely (Z7 probe red, blocks test-all)

Status: done — closed 2026-09-13 (see Comments); archived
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

## Diagnosis executed (scratch-loop, 2026-08-04)

Ran the sketch the decision asked for, on radiobox-vm (piper image
`v1.0.0-02aaf49`, pipewire `trixie-aebefcf`, both up 2 days). Three findings:
the split is answered, the issue's leading hypothesis is dead, and there is a
code defect underneath that is real whether or not the stall ever returns.

### 1. The split: synthesis is not the problem, playback is 100% of the latency

`pw-play` and `piper` timed separately inside the container, same 250-char text:

```
piper   (synthesis)  1 s, 0 s, 1 s          ← constant, sub-second
WAV produced         13.56 s of audio @ 22050 Hz
pw-play (playback)   13, 14, 14, 13, 14, 13 s
```

**`/speak` blocks for the real-time duration of the audio.** End-to-end the same
text is 13.96–14.79 s over 12 consecutive requests — synthesis plus exactly one
playback, no overhead, no drift across a run. So the reported latency profile
needs no explanation at all: the 2026-07-27 "0.75 s" was short text and the
"8.0/8.3 s" was ~8 s of audio.

The consequence for this issue is sharp: **a >20 s stall on Z7's 18-character
utterance can only be `pw-play`.** Synthesis has no mechanism to take that long
and never varied. That is the split the decision asked for, and it did not need
`strace` to get it.

### 2. Not reproducible, and the stale-socket hypothesis is disproven

67 `/speak` requests today, zero stalls, across three shapes chosen to cover the
issue's own repro handle and its theory:

| what | result |
|---|---|
| 12 × consecutive long text (the "1-in-3 stalled" handle) | 12/12 200, 13.96–14.79 s |
| 40 × the exact Z7 payload `{"text":"Radiobox TTS smoke"}` | 40/40 200, ~1.9 s |
| 15 × immediately after `systemctl restart radiobox-pipewire` with piper left running | 15/15 200, ~1.9 s |

That third row kills the leading theory. The issue reasoned from "piper was 36 h
old vs pipewire container 23 h" toward a stale-socket condition; restarting
PipeWire *underneath* a live piper is that condition, deliberately induced, and
`/speak` was unaffected — `pw-play` reconnects to the recreated socket in the
shared volume per invocation. Note also that the pre-existing state already had
pipewire started 421 s *after* piper and was healthy, so the age ordering alone
was never sufficient either.

Nor was it fixed by anything we shipped: `git log --since=2026-07-25` over
`tts/` and the pipewire quadlet templates is **empty**. The stall is
state-dependent and currently latent, not resolved.

### 3. The defect that is real regardless: `/speak` has no timeout on either child

`run_speak` spawns two child processes and awaits both **unbounded**:

- `tts/src/main.rs:219-222` — `piper.wait_with_output().await`
- `tts/src/main.rs:314-320` — `pw-play … .output().await` (pipewire path)
- `tts/src/main.rs:284-290` — `aplay … .output().await` (alsa path)

There is no `tokio::time::timeout` anywhere in the path. A child that never
exits wedges the axum handler forever, which is *precisely* the reported
symptom — "accepts the TCP connection then never responds", curl timing out
identically at 10 s, 30 s and 60 s. It also explains why restarting
`radiobox-piper` didn't help: a fresh service still spawns `pw-play` against
whatever the sink is doing.

Two follow-on consequences of the same missing bound:

- **The temp WAV leaks on a stall.** `cleanup()` (`main.rs:269-274`) is only
  reached *after* the await returns, so a wedged playback strands its file in
  `/tmp/radiobox-tts` for the life of the container.
- **The orchestrator's client timeout does not stop the server-side work.** It
  gives up (`tts_timeout`, the taxonomy from `616b91f`) while `pw-play` keeps
  holding the stream — so the client-side fix already shipped cannot recover
  the sink, only report on it.

Worth recording while it is in view: `tts_timeout_secs` is **10 s** for
`group_vars/all.yml` (so the VM) and 30 s for the Pi, against a 500-char
`/speak` cap. At the measured 13.56 s of audio per 250 chars, the cap implies
~27 s of playback, so on the VM any reply past roughly 185 characters exceeds
its own TTS timeout by construction, and the Pi's 30 s has almost no headroom.
Z7 itself is safe — 18 chars against `--max-time 20`.

### What is left: one decision

The fix is to bound both children and return a typed error naming the stalled
stage (`synthesis_timeout` vs `playback_timeout`), killing the child and running
`cleanup()` on expiry. This is not papering over Z7 in the sense the decision
forbade — Z7 still goes red on a stall, but with a diagnosis attached instead of
a bare curl `000`, which is the same argument that motivated `voice-help/05`.

The open question is the **shape of the playback bound**, and it needs an answer
before anyone implements:

- a constant is wrong — legitimate playback reaches ~27 s at the 500-char cap,
  so any constant tight enough to catch a stall quickly would truncate real
  speech;
- deriving it from the WAV (`wav_duration × k + margin`) is the honest form,
  since the service already parses the WAV header for the warm-up lead-in
  (`parse_pcm_wav`, `main.rs:341`), so the duration is free. `k` and the margin
  are the call to make.

Synthesis is easier — it never exceeded 1 s, so a flat generous bound is fine.

Once that is answered this is a small, well-bounded loop item entirely inside
`tts/src/main.rs`, with an obvious test surface: the crate's existing `/speak`
handler tests already cover the typed-error shapes.

## Decision (mazda, 2026-08-05)

**Derive the playback bound from the WAV; flat bound for synthesis.**

- playback: `bound = wav_duration + 5s`. The service already parses the WAV
  header for the warm-up lead-in (`parse_pcm_wav`, `main.rs:341`), so the
  duration is free. This scales with the text instead of being one loose
  constant: Z7's 18-char smoke gets ~6.5s, a 250-char reply ~18.6s, the
  500-char cap ~32s.
- synthesis: flat 30s. Piper never exceeded 1s in the measurements above, so
  there is nothing to scale to.
- On expiry: kill the child, run `cleanup()`, and return a typed error that
  names the stalled stage (`playback_timeout` / `synthesis_timeout`) rather
  than today's single `synthesis_failed`.

Explicitly NOT papering over Z7: a stall still fails the probe, but now with a
diagnosis attached instead of a bare curl `000`.

## Open caveat on the 5s margin — VM-only data, unverified on the Pi

Raised by the critic pass on 2026-08-05 and **deliberately not resolved by the
loop**, because it is a judgement about prod audio, not a code question.

The `wav_duration + 5s` bound introduces a failure mode that did not exist
before. Previously a slow-but-working `pw-play` always finished — the
orchestrator might give up and log `tts_timeout`, but the speaker still spoke
the complete sentence. Now, once a *legitimate* playback overruns its bound,
the child is SIGKILLed mid-utterance and the user hears a reply cut off
mid-word. A hang has been traded for a truncation.

The 5s figure was sized from six samples of one 250-char clip **on the dev VM**
(13, 14, 14, 13, 14, 13 s). It has never been measured on the Pi, which is the
hardware the issue exists to protect and the one with the contention the VM
does not have (cf. the XVF/PipeWire notes). Overrunning by >5s on a ~13s clip
would be a 38% overshoot — a severe stall rather than ordinary scheduler
jitter, so the margin is probably generous. "Probably" is doing real work in
that sentence.

Two ways to close it, whichever mazda prefers:

1. Take one jitter sample on the Pi — loop a long `/speak` and record the
   spread — and either confirm 5s or set the margin from the real number.
   Deliberately not done unattended: it makes the kitchen speaker talk.
2. Accept it on the record as a VM-derived number carried to the Pi unverified,
   and let the first truncated reply be the signal.

The change does not reach the Pi until someone deploys, so there is no rush —
but this should be a conscious call before `make update-pi`, not a surprise.

## Follow-ups recorded, not fixed here

- **The client still gives up first for long replies.** `tts_timeout_secs` is
  10s (VM) / 30s (Pi) against a 500-char `/speak` cap of ~32s of audio. So for
  anything past ~90 chars on the VM, the orchestrator reports `tts_timeout`
  before the server-side bound could fire. The new `playback_timeout` is
  reliably observable only on short-to-medium replies — which are the least
  likely to stall. Worth revisiting the client budget alongside this.
- **`aplay` / `pw-play` non-zero-exit failures are still labelled
  `synthesis_failed`.** Pre-existing mislabelling, now codified in
  `timeouts.rs`'s `From<String>` impl. Cosmetic, but it is in the taxonomy's
  authoritative home now.

## Comments

### 2026-08-05 — implemented (scratch-loop, opus-implementer)

Both Piper children are now bounded, and a stall is reported as a *typed stage
failure* instead of hanging until the client's budget expires.

- `tts/src/timeouts.rs` (new) owns the whole taxonomy: `SYNTHESIS_TIMEOUT` 30s
  flat, playback bound = WAV duration + `PLAYBACK_MARGIN` 5s, `PLAYBACK_FALLBACK`
  40s when the WAV can't be parsed, and `SpeakErrorKind{SynthesisFailed,
  SynthesisTimeout, PlaybackTimeout}`. `From<String>` keeps every pre-existing
  failure path on `synthesis_failed`, so the success path and all old error
  strings are byte-identical.
- `run_bounded_synthesis` / `run_bounded_playback` **derive their own bounds**
  rather than taking one as an argument. That was a deliberate second pass: the
  first version passed the bound in, and weakening it at the call site left the
  suite fully green — the entire fix was revertible unnoticed. With the bound
  owned by the helper the mutation is no longer expressible in `main.rs`.
- On expiry the child is killed (`kill_on_drop`) and `cleanup()` removes the
  temp WAV. A *spawn* failure now cleans up too — that leak was pre-existing.
- `crates/radiobox-orchestrator/src/tts.rs` gained `TtsError::SynthesisTimeout`
  / `PlaybackTimeout` (kinds `synthesis_timeout` / `playback_timeout`), kept
  distinct from the spec'd `Timeout`/`tts_timeout`, which remains the
  client-side budget error. Without these the new kinds collapsed to
  `internal` and the stage name was lost in transit.
- `deploy/test-all.sh` now runs `cd tts && cargo test`. **`tts/` declares its
  own `[workspace]`, so its tests had never run in the gate** — 11 pre-existing
  tests were dead weight in CI. That is a second, unrelated defect this issue
  turned up.

Test evidence: tts 25 pass (was 11), orchestrator `tts::` 9 pass (was 6),
`make test-local` EXIT=0, size gate 26/26 (`main.rs` 797 → 737 lines).
Mutation-verified independently by the coordinator, not just self-reported:
weakening the synthesis bound to 99999s → RED (1 test); deleting the two new
`map_error` arms → RED (2 tests, `left: "internal" right: "synthesis_timeout"`).
Both restored byte-identically, both suites green after.

Still open, deliberately: the 5s margin has never been measured on the Pi, and
`tts_timeout_secs` (10s VM / 30s Pi) still expires before the server-side bound
for long replies — see the two sections above, both unchanged by this work.

### 2026-08-05 — deployed to the Pi

`make test-all` green (exit 0, zero failures) against radiobox-vm carrying this
build — including **probe Z7, the Piper /speak smoke this issue was filed
against, at 1917 ms**. Then `make update-pi` (exit 0) and `make verify-pi`
(exit 0, 51 checks). Pi now runs `radiobox-piper:v1.0.0-1d4059a` and
`radiobox-orchestrator:debian-bookworm-1d4059a`.

So the 5s margin is now live on the Pi **still unmeasured there** — that was a
deliberate call by mazda, not an oversight. What remains is one listen: play a
long reply on the kitchen speaker and confirm it is not clipped at the end. If
it is, the margin is the suspect and `PLAYBACK_MARGIN` in `tts/src/timeouts.rs`
is the single knob.

Unrelated blocker found and fixed en route: `make deploy-vm` failed on the
whatsapp image-tag shape assertion because git had widened its auto
abbreviation from 7 to 8 chars as the repo grew, while the jj backend stayed
pinned. That broke *every* deploy regardless of content. Fixed in `c8d28fab`.

### 2026-08-31 — recurred on the VM; the symptom has changed shape

Hit again running `make test-all` as the final gate for the
architecture-debt Unit A deletions (`.scratch/architecture-debt-survey/02`).
As in 2026-07-26, **nothing was deployed in that session** — the VM was running
`radiobox-piper:v1.0.0-1d4059a` and `radiobox-orchestrator:debian-bookworm-f2cac1b`,
both predating the commits under test, and `make test-vm` verifies the deployed
stack rather than rebuilding. So this is again pre-existing, not a regression.

**The 2026-08-05 bound is doing its job.** The failure is no longer an
indefinite hang — `/speak` now returns promptly with a typed error:

```
HTTP 500
{"error":"playback_timeout","message":"pw-play playback did not finish within 5.6s (bound = 0.6s of audio + 5s margin)"}
```

That is the WAV-derived bound converting a wedged request into a bounded,
diagnosable failure. The underlying PipeWire stall is unchanged; only its
presentation improved.

**Two PipeWire daemons are running,** which is the shape of the Pi problem
recorded in the `pi-pipewire-xvf-reenumeration-spinloop` memory (host
login-session daemon vs container daemon, fighting over the card). On the VM
right now:

- host: `1340 pipewire`, `1341 pipewire-pulse`, `1342 wireplumber`
- container `radiobox-pipewire`: `33 pipewire`, `34 pipewire-pulse`

The container sees 7 nodes and the expected sinks (`kitchen`, `living_room`,
`kitchen_mic`). Worth checking whether the durable systemd mask that fixed the
Pi (shipped in Ansible as `xvf3800_init` + `verify-pi`) was ever applied to the
Fusion VM — if not, that is the obvious next experiment, and it would explain
why this is intermittent on the VM but settled on the Pi.

**Probe ZW6 (fixture-mode wakeword round-trip) fails alongside it** and is very
likely downstream — no TTS means no spoken answer to complete the round-trip.
Worth confirming they rise and fall together before treating ZW6 as its own bug.

Also noted while gating, unrelated to Piper and now fixed by itself:

- **Probe T was a false alarm from host-IP drift, not a service fault.**
  `/etc/hosts` pins `radiobox-vm` to `192.168.158.130` while the VM is actually
  on `192.168.158.129`; `~/.ssh/config` hardcodes the correct address, so ssh
  works and every hostname-based `curl` in the probes times out. Re-running with
  `VM_HOST=192.168.158.129` turned Probe T green. This is the drift already
  recorded in the `radiobox-dev-vm-fusion-nat` memory; consider fixing
  `/etc/hosts` so the two agree.
- **Probe E (gluetun health) was transient** — the preceding run's Probe J/K
  deliberately restarts gluetun, and the next run checked while OpenVPN was
  still reconnecting (`ping-restart` at 20:00:56, `Initialization Sequence
  Completed` at 20:01:09). It settled to `Up (healthy)` with
  `vpn.connected: true`, `detected_country: "GB"` on its own. Back-to-back
  `test-all` runs will reproduce it.

**2026-09-13 (Claude, triage sweep):** Closing on three observations:

1. **The Pi bound is not too tight.** The signal this issue named for "5 s margin
   is too small" is a `playback_timeout` error from `/speak`; Loki shows **zero**
   on `radiobox-piper.service` in the last 30 days of prod, across every spoken
   reply the household got.
2. **The VM stall has not recurred.** `make test-vm` ran green on 2026-09-11 and
   2026-09-12 (the `bbc-episode-topic-and-list` gates), Probe Z7 included.
3. **The "two PipeWire daemons" question is answered.** On the VM today the only
   `pipewire`/`wireplumber` processes are the container's; the host has no
   `pipewire.*` user units at all (`systemctl --user is-enabled` → not-found).
   Whatever was running host-side on 2026-08-05 is gone.

If Z7 goes red again, the bounded typed error (`playback_timeout`, with the
WAV-derived bound in the message) is the thing to read first.
