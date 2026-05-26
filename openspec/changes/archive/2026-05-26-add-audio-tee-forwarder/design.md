## Context

The proposal established WHY a forwarder daemon is structurally necessary: pure ALSA cannot satisfy "concurrent writers AND mismatched-rate fan-out" because `dmix` requires an `hw` slave and `multi` requires uniform slave rates — the two USB cards (XVF3800 16 kHz, Apple A2049 dongle 48 kHz) are rate-locked at the kernel-driver level. Four configurations were tested empirically on `radiobox-pi` on 2026-05-25 and exhibit this triangle (see `.scratch/xvf3800-tee-aec-reference-external-dac-playback/`).

**Current state:**
- Five satellite services write to `plug_XVF3800` concurrently via `dmix_XVF3800` (16 kHz): canned-ack, piper TTS, mpv (BBC), librespot (Spotify), voice-timers chime.
- Wake-word capture is independent of playback (separate `hw:Array` capture endpoint).
- XVF3800's on-chip DAC drives the A10 MkII W via a 3.5 mm jack (which physically caps fidelity at the chip's 16 kHz USB endpoint).
- Apple A2049 dongle is wired (USB-A via adapter through a powered USB-C hub that also PD-powers the Pi 5) and enumerated as ALSA card `A` (`05ac:110a`).
- XVF3800's 3.5 mm jack is physically disconnected from the A10; A10's Aux In is now driven by the dongle.

**Constraints:**
- Multiple existing services as concurrent writers. Cannot serialize without a major orchestrator refactor.
- AEC correctness depends on the chip receiving the same audio it should be cancelling from the mic feed, **with timing aligned to the acoustic latency through the dongle + A10 + room**.
- Two USB cards on independent crystals → unavoidable clock drift over multi-hour playback.
- dmix shared memory is keyed by `ipc_key`; per `project_alsa_dmix_ipc_namespace`, all dmix attachers must share the same IPC namespace (`--ipc=host`) or each container silently creates its own dmix and they contend on the hw slave.
- Existing deploy shape: Quadlet containers via `quadlet_install` role, with `image_delivery` building per-service-rev image tags. Pi and UTM mirror each other (`feedback_pi_mirrors_utm`).
- Existing ALSA shape: `satellite/etc/asound.conf` baked into satellite/tts/resolver container images at build time; librespot bind-mounts a host-rendered copy at `/etc/radiobox/asound.conf`.

**Stakeholders:** solo developer; production target is the single kitchen Pi 5 (`project_deployment_single_household`).

## Goals / Non-Goals

**Goals:**
- One ALSA sink (`plug_tee`) that all five concurrent writers can use, behaving like the existing `plug_XVF3800` from the caller's perspective.
- Fan out identical audio to both the XVF3800's USB-IN (AEC reference, 16 kHz) and the Apple dongle (physical playback, 48 kHz native), **with the chip's reference timing-aligned to the audible path within the chip's adaptive AEC delay tracker window**.
- **Preserve AEC reference correctness** by downmixing app audio to mono before fan-out (per D13). The XVF3800's AEC is mono-reference (uses only L channel of its USB input); writing true stereo would feed the chip half the signal the mic acoustically hears. The A10 MkII W is a single-driver speaker, so dual-mono on the dongle costs nothing audibly.
- Production-quality reliability: per-output xrun recovery, per-device reopen on USB drop, drift bounded enough that the chip's AEC adaptive delay tracker keeps up, error isolation so a stuck dongle does not block the XVF reference (and vice versa).
- Stable device identity: dongle is addressable by a deterministic `hw:CARD=Dongle` id, not the kernel's auto-assigned `A`, before cutover.
- Validatable phased rollout where each phase has an objective gate before the next phase begins.
- No regression in wake-word capture accuracy under loud playback (false-reject and false-accept rates ≤ current 16 kHz baseline).

**Non-Goals:**
- Migrating Radiobox audio to PipeWire or PulseAudio.
- Supporting 24-bit or 32-bit source audio (all current sources are 16-bit).
- Replacing the Seeed firmware request.
- A fully-featured voice-volume retarget abstraction. The cutover ships with either Option A (CTL retargeted to dongle) or Option B (degraded mode + follow-up); a unified `radiobox-volume` daemon is a separate change.
- Multi-output use beyond two cards. The daemon is hard-coded for the dongle+XVF3800 topology.

## Decisions

### D1. Transport format: `S16_LE / 48 kHz / stereo` ; daemon-internal format: mono after downmix

The loopback/dmix/reader transport runs at S16_LE / 48 kHz / **stereo** — matches what application sources produce (mpv at 48k stereo, librespot at 44.1k stereo upsampled, piper at 22050 mono auto-promoted), so callers can write to `plug_tee` with no awareness of downstream channel handling.

The daemon's reader performs **stereo → mono downmix immediately after the loopback read** (see D14 for rationale and formula). Internal queues, resampler, delay buffers, and per-output workers all carry mono frames. Each output worker writes **dual-mono** (the same mono on both L and R channels) to its stereo USB device.

**Alternatives considered:**
- `S32_LE`: gives headroom against dmix sum-clipping. **Rejected**: all current sources are 16-bit; the bit-depth wouldn't propagate end-to-end. Dmix's `autoclip` covers the rare overlap case.
- `Float32`: simpler resampler arithmetic. **Rejected**: not the native ALSA path for any source; conversion overhead at every layer.
- `44.1 kHz` (matches Spotify Ogg natively): **Rejected**: 48 kHz is the most universal source format and the dongle's native rate.
- Mono loopback (downmix in dmix layer rather than daemon): **Rejected**: dmix can't downmix; would have to put a `route` PCM in front of dmix, complicating the asound.conf and giving every app a "this PCM is mono" surface that violates the "behaves like plug_XVF3800" goal in D5/audio-tee spec.

### D2. Resampler crate: `rubato`

Used in the daemon for the 48 → 16 kHz downsample on the XVF3800 branch.

**Alternatives considered:**
- `libsamplerate` via Rust bindings: highest quality, but adds a C build dep on Pi cross-compile.
- `dasp_signal` / `dasp_interpolate`: too low-level (sample-by-sample).
- Hand-rolled polyphase FIR: yak-shaving.
- **Chosen**: `rubato` — pure Rust, polyphase FIR with anti-aliasing, supports run-time ratio changes (load-bearing for drift correction in D6), suitable quality for an AEC reference.

### D3. snd-aloop card index pinned to `10`

Module loaded via `/etc/modules-load.d/snd-aloop.conf` with `options snd-aloop index=10`.

Pins `hw:Loopback,0,0` (writer) and `hw:Loopback,1,0` (reader) to a known position regardless of USB enumeration order.

### D4. dmix slave on aloop: period 1024 frames, buffer 4096 frames

Matches the conventions in `dmix_XVF3800` and `dmix_C50`. 1024 frames @ 48 kHz = ~21 ms per period; 4 periods = ~85 ms buffer.

### D5. Daemon architecture: one reader + one output worker per sink, bounded queues, error isolation

The MVP "blocking single-threaded read → write-to-A → resample → write-to-B" design originally proposed is too brittle for production. Per critique: a stuck dongle would block the XVF write, breaking AEC. Per-output independence is required.

**Architecture:**

```
        ┌──────────────────────────────────────────────────────┐
        │ Reader thread                                        │
        │   Blocking read 1 period from hw:Loopback,1,0        │
        │   (48 kHz S16_LE stereo, 1024 frames)                │
        │   Downmix stereo → mono in place: (L+R)/2 − 3 dB     │
        │   Enqueue mono frames to both workers                │
        └───────────────┬─────────────────┬────────────────────┘
                        │                 │
              bounded queue          bounded queue
              (dongle, depth 8)      (xvf, depth 8)
              mono frames @ 48k      mono frames @ 48k
                        │                 │
          ┌─────────────▼──────┐   ┌──────▼─────────────┐
          │ Dongle worker      │   │ XVF worker         │
          │ Dequeue mono       │   │ Dequeue mono       │
          │ Adaptive resample  │   │ Resample 48→16k    │
          │   48k → 48k        │   │   (adaptive ratio) │
          │ Promote mono →     │   │ Promote mono →     │
          │   dual-mono stereo │   │   dual-mono stereo │
          │ Optional per-out   │   │ Optional per-out   │
          │   delay buffer     │   │   delay buffer     │
          │ Blocking write     │   │ Blocking write     │
          │ to hw:CARD=Dongle  │   │ to hw:CARD=Array   │
          │ at 48 kHz stereo   │   │ at 16 kHz stereo   │
          │ Recover xrun       │   │ Recover xrun       │
          │ Reopen on -ENODEV  │   │ Reopen on -ENODEV  │
          └────────────────────┘   └────────────────────┘
```

**Properties:**

- **Error isolation.** If the dongle goes -ENODEV mid-stream, the dongle worker loops in its reopen path, logs loudly, and the queue between reader and dongle worker fills until back-pressure policy fires on the dongle branch alone. The XVF worker keeps draining its independent queue, so AEC reference continues. Same in reverse for the XVF.
- **Drop-oldest is a failsafe, not steady-state.** Under healthy operation, the per-output adaptive resampling in D6 keeps each queue bounded near its target depth without drops. Drop-oldest only fires when one output's ratio adjustment has been pegged at its ±cap (default ±2%; see D6 below) for sustained periods AND its queue is still filling — which means the output is genuinely stuck (hw fault, USB drop, kernel issue), not just drifting. Reader never blocks; back-pressure stays scoped to the stuck branch.
- **Per-output `delay_ms`** (default 0, calibrated in Phase 4) inserted as a fixed-length ring buffer between the queue and the write call. Decoupled from the queue-depth control loop — its job is solely to provide the calibrated AEC reference offset. See D12.

**Alternatives considered:**
- Single-threaded blocking (original proposal): **Rejected** per critique — one stuck device blocks all paths.
- async/tokio: **Rejected** — no concurrency benefit beyond what threads provide; heavier dep; ALSA crate's async story is unsettled.
- One thread, `poll()` over both fds: more complex than three threads, no advantage given the independent failure isolation goal.

**Chosen**: three POSIX threads (reader + 2 workers), bounded `crossbeam::channel` queues, blocking ALSA calls within each worker. Single binary, ~400–600 lines of Rust.

### D6. Drift management: per-output adaptive resampling against each output's own clock

The daemon bridges **three independent clocks**, not two:

1. **Reader / loopback clock** — the rate at which the daemon's reader thread pulls frames from `hw:Loopback,1,0`. This is determined by how fast upstream writers fill the loopback (their pacing tracks ALSA's reported rate from dmix, which in turn tracks the daemon's drain rate from the capture side). For control purposes, treat it as an unknowable nominal rate that the writers will follow.
2. **Dongle hardware clock** — Apple A2049's USB UAC crystal, ±50 ppm typical.
3. **XVF3800 hardware clock** — Seeed's USB UAC crystal, ±50 ppm typical.

All three drift independently. Per critique, the original "dongle is master" model leaves a hole: if the loopback's effective rate runs slightly faster than the dongle, the dongle queue fills monotonically and eventually drops samples (or back-pressures the reader, which stalls the XVF reference too). The audible path can drift against the loopback source.

**Revised model: each output worker runs its own queue-depth controller.** No global master.

- **Per-output target queue depth.** Each worker targets ~4 periods of buffered samples (~85 ms at 48 kHz). This is the "centered" state — gives headroom against transient stalls in both directions.
- **Per-output control loop.** Every N periods (N=50, ~1 s), the worker reads its own ALSA `snd_pcm_avail` and derives queued = buffer_frames − avail. If queued > target, the worker nudges its resampler ratio **down** (fewer output frames per input → buffer drains). If queued < target, nudges ratio **up**. Nudge magnitude and cap committed at Phase 3 task 4.4 after observing actual drift: **CONTROL_STEP = 0.00005 (±50 ppm per tick) and CONTROL_RATIO_CAP_RELATIVE = 0.02 (±2 %)**. The original design proposed ±0.001 % / ±0.5 %, but a 5-min observation showed those couldn't drain the Apple A2049 dongle's startup buffer overfill before pegging at the cap — wider headroom + faster step keeps the controller responsive without chattering (50 ppm is still 400× inside the ±2 % cap). ALSA's `snd_pcm_avail` returns FREE-SPACE frames, so the controller must derive queued explicitly; pinning `buffer_frames = BUFFER_PERIODS × period_size` (default 8 periods, env-overridable) keeps the setpoint stable across devices that otherwise pick wildly different default buffers (the dongle's ALSA default was ~94 periods).
- **Dongle worker uses 48 kHz → 48 kHz adaptive resampling.** Nominal ratio = 1.0. In steady state, ratio settles at `dongle_hw_rate / reader_rate`, which is within ±100 ppm of 1.0. The rubato resampler handles tiny non-unity ratios at negligible CPU cost.
- **XVF worker uses 48 kHz → 16 kHz adaptive resampling.** Nominal ratio = 1/3. Settles at `xvf_hw_rate / reader_rate ÷ 3`. Same rubato resampler, just at a different nominal ratio.
- **Calibrated AEC delay is decoupled.** The per-output `delay_ms` fixed-length ring buffer (D12) lives between the queue dequeue and the resampler input on the XVF branch. The control loop keeps queue depths bounded; the ring buffer adds the calibrated offset between dongle write time and XVF write time for the same input sample. AEC delay alignment doesn't depend on inter-worker coordination — it falls out of the fixed delay buffer plus equally-centered queues on both sides.
- **Dead zone around target.** The controller skips ratio nudges when queued is within ±CONTROL_DEAD_ZONE_PERIODS (default 1 period) of target. Without this, the P-controller oscillates across the full buffer range (observed in the task 4.4 initial 30-min run: dongle queue swinging min=1040 max=8192 with 14 xruns). The dead zone lets the ratio settle at whatever value balances the clocks without accumulating overcorrection.
- **Xrun preserves ratio.** On xrun (-EPIPE), the worker flushes the output accumulator and hard-resets the resampler's internal FIR state at the **current** ratio (not target). The current ratio is the controller's best clock-matching estimate; resetting to target_ratio throws it away and restarts the oscillation cycle. The other worker is unaffected.

**Control objective** (the daemon's invariant in steady-state operation): every output queue stays near its target depth despite three independently drifting clocks, and the XVF reference write trails the dongle write for the same input sample by `xvf_delay_ms ± queue jitter`.

Parameters calibrated at Phase 3 task 4.4 against the deployed Pi via three 30-min runs with pink noise through plug_tee:
- Run 1 (no dead zone, ratio reset on xrun): 14 dongle xruns, queue min=1040 max=8192, ratio hitting ±2% cap. P-controller oscillated across the full buffer.
- Run 2 (1-period dead zone, ratio preserved on xrun): 2 dongle xruns, queue p5=1056 p95=7424, zero cap saturation. Oscillation damped; residual overshoot from accumulated corrections passing through the zone.
- Run 3 (2-period dead zone, ratio preserved): 111 dongle xruns — wider zone amplified overshoot by giving accumulated corrections more traversal room. Reverted.

Committed defaults (from run 2): CONTROL_INTERVAL_PERIODS=50, CONTROL_STEP=0.00005, CONTROL_RATIO_CAP_RELATIVE=0.02, QUEUE_DEPTH_TARGET_PERIODS=4, BUFFER_PERIODS=8, CONTROL_DEAD_ZONE_PERIODS=1. All six overridable via RADIOBOX_AUDIO_TEE_* env vars on the Quadlet so on-Pi tuning doesn't require a rebuild. If the Phase 4 2-hour soak fails the p95 ±2-period gate, the next tuning lever is proportional step scaling (step proportional to distance from dead zone boundary rather than fixed).

**Alternatives considered:**
- **Dongle as fixed master, XVF adaptive against dongle only.** This was the original D6. **Rejected per critique**: ignores the loopback-vs-dongle drift, so the audible queue can fill or starve over hours.
- **Reader as master, both outputs adaptive against reader.** Functionally equivalent to per-output control loops (queue depth IS the divergence between reader rate and output rate), but framing it as "reader master" misleadingly suggests reader has a stable clock to align to. Reader's rate is itself a function of upstream writer pacing, which is itself a function of ALSA's reported rate, which is circular. Per-output queue-depth control is the correct framing.
- **No drift correction, large buffers.** **Rejected**: ±50 ppm × 2 hours = 360 ms drift between any pair of clocks, overflows reasonable buffers within a typical soak.
- **Drop/insert samples instead of resampling.** **Rejected**: audible artefacts in the audible path; corrupts AEC reference on the XVF branch.

### D7. Per-output failure handling matrix

| Failure | Daemon behaviour | User-visible effect |
|---|---|---|
| Daemon crash | systemd `Restart=on-failure`, 5 s backoff | Brief audio gap; resumes after restart. |
| Dongle USB drop | Dongle worker catches `-ENODEV`, logs at error, retries open every 5 s. XVF worker unaffected. | Silent A10 until reopen. Wake still works (AEC ref still flowing). |
| XVF USB drop | XVF worker catches `-ENODEV`, logs at error, retries open every 5 s. Dongle worker unaffected. | Audible playback continues. AEC degraded — wake may not fire during playback until chip re-enumerates. |
| Both gone | Both workers in retry loop; reader continues but queues fill and drop-oldest. | Silent. Recovery automatic when either device returns. |
| aloop `-ENODEV` (module unloaded) | Reader exits, daemon exits, systemd restarts. Will fail to start cleanly until module reloaded. | Operator intervention needed. |
| Dongle write returns short-write or stall ≥5 s | Worker treats as effective -ENODEV: close, reopen. | Brief silence on the audible side. |

### D8. Container deploy via Quadlet; ALL writer containers carry `--ipc=host`

The daemon: new `radiobox-audio-tee.container`. Built from `crates/radiobox-audio-tee` via `image_delivery`. Runs with `--device=/dev/snd`, `--ipc=host`.

**The non-obvious requirement** flagged by critique #2: the daemon's `--ipc=host` is necessary but not sufficient. Every other container that opens `plug_tee` (which routes to `dmix_aloop`) also needs `--ipc=host`, because dmix uses SysV shared memory keyed by `ipc_key 47114713`. A container with a private IPC namespace cannot attach to that shared memory segment — it would silently create its own dmix instance, and the two dmixes would then contend on `hw:Loopback,0,0`, defeating the entire concurrency story.

**Mandatory audit** during Phase 5: every Quadlet template under `deploy/ansible/roles/quadlet_install/templates/` that opens `plug_tee` must declare `IPCNamespace=host` (or equivalent Podman directive). The list is at minimum: `radiobox-satellite`, `radiobox-piper`, `radiobox-orchestrator` (canned ack), `radiobox-librespot`. Plus any voice-timers chime path.

### D9. systemd ordering

```
sound.target
  └── radiobox-audio-tee.service          [After=sound.target]
        └── radiobox-satellite.service    [After=radiobox-audio-tee.service]
        └── radiobox-piper.service        [After=radiobox-audio-tee.service]
        └── radiobox-orchestrator.service [After=radiobox-audio-tee.service]
        └── radiobox-librespot.service    [After=radiobox-audio-tee.service]
```

Writers must not try to open `plug_tee` before the daemon is consuming the aloop capture side — otherwise dmix attaches to aloop, fills the loopback buffer with no drain, and xruns immediately.

### D10. Rollback path preserved

`plug_XVF3800`, `plug_C50`, and all their helpers stay in `asound.conf`. Rollback:

1. `systemctl stop radiobox-audio-tee.service`
2. Revert the five `host_vars/radiobox-pi.yml` knobs from `plug_tee` to `plug_XVF3800` (chime to `plug_XVF3800_chime`)
3. If volume retargeted (Option A from proposal), revert `resolver_alsa_device` to `hw:CARD=Array` and `resolver_alsa_mixer_control` to `PCM`
4. Redeploy: `make deploy-pi` (no image rebuild needed)
5. Hardware: replug XVF3800 3.5 mm jack into A10, unplug dongle (manual)

Steps 1–4 take ~30 seconds. Step 5 takes a minute.

### D11. Stable dongle ALSA card id via udev

New file `deploy/ansible/roles/.../files/85-radiobox-dongle.rules` deployed to `/etc/udev/rules.d/85-radiobox-dongle.rules`:

```
# Apple USB-C to 3.5mm Headphone Jack Adapter (A2049)
# Pin to stable ALSA card id "Dongle" so asound.conf and the
# radiobox-audio-tee daemon can refer to hw:CARD=Dongle regardless
# of USB enumeration order.
ACTION=="add", SUBSYSTEM=="sound", ATTRS{idVendor}=="05ac", ATTRS{idProduct}=="110a", ATTR{id}="Dongle"
```

Asound.conf and daemon both refer to `hw:CARD=Dongle`. Verified during Phase 2 by rebooting the Pi and confirming `cat /proc/asound/cards` shows `Dongle` as the short-id for the dongle card.

**Why this can't be deferred** (overriding original "Out of scope"): a bus rescan or a transient USB drop can cause the dongle to re-enumerate as `B`, `C`, etc. The daemon would then fail to reopen its output and the asound.conf would route to whatever card is at the old `A` slot. Either failure mode silently misroutes audio. Stable id is load-bearing for production reliability.

### D12. AEC alignment: configurable per-output `delay_ms`

The two output paths have different acoustic latencies:

- **Dongle path**: daemon write → dongle USB → dongle DAC → 3.5 mm → A10 amp → speaker → air → XVF3800 mic. Estimated 50–150 ms end-to-end depending on A10 buffer setting (Low ≈ 70 ms vs High ≈ 800 ms — see scratch README).
- **XVF reference path**: daemon write → XVF3800 USB → chip AEC reference port. Estimated 5–20 ms (digital only, no acoustic transit).

For AEC to cancel correctly, the reference samples must arrive at the chip's AEC engine **at the same time** as the corresponding acoustic signal arrives at the chip's mics. So we have to deliberately **delay the XVF reference path** to match the dongle's acoustic path.

**Daemon implementation:**

- Each output worker accepts a `delay_ms` config knob (default 0).
- The delay is applied as a ring buffer between the worker's queue dequeue and the ALSA write call.
- Phase 4 calibration uses the chip's **internal mux feedback** rather than only an external PCM-vs-mic measurement. The XVF3800 exposes its internal AEC reference channel via the `AUDIO_MGR_OP_*` configurable output mux (XMOS firmware spec). Procedure:
  1. Configure the chip's output mux via `xvf_host` to expose the internal AEC reference channel on the chip's USB capture endpoint.
  2. Generate a 50 ms 1 kHz tone burst through `plug_tee` (which downmixes to mono per D13 and writes dual-mono to both outputs).
  3. Capture from the XVF3800: both the AEC reference channel (chip-internal, what the AEC sees) AND the mic channel (chip-internal, what the AEC tries to cancel).
  4. Cross-correlate the captured AEC reference against the captured mic feed → peak lag = causal delay the chip's AEC actually sees, including the chip's own pipeline latency. This is the number that matters for `xvf_delay_ms` calibration.
  5. Also confirm the chip-internal reference signal matches what the daemon sent (the 50 ms 1 kHz burst). If they diverge, the daemon's mono downmix or the rate-conversion path is corrupting what the chip uses as reference — the change is broken.
- This is materially better than the click-track-via-external-PCM approach (scratch README §Phase A): that approach assumes the chip's USB-IN-to-AEC-reference path has zero internal latency, which is not true. Using the internal mux feedback measures end-to-end inside the chip.
- The chip's own `AUDIO_MGR_SYS_DELAY` register (currently 12 ≈ <10 ms, Seeed factory default, never measured) tunes the chip's expectation of host-side latency. After this daemon ships, the chip's notion of host latency is the daemon delay + USB transit, which the calibration above measures and feeds back into the `xvf3800_init` role's tuning.

**Trade-off**: bigger XVF delay = more latency between sample-write and AEC-ref-arrival. We can absorb a few hundred ms in the AEC reference branch without affecting the audible path (the dongle write keeps going at zero delay; audible latency is fixed by the dongle path).

### D13. Mono downmix before fan-out (mandatory for AEC correctness)

The daemon's reader thread downmixes incoming stereo loopback samples to mono **before** enqueuing to either output worker. Both output workers carry mono frames internally and promote to dual-mono stereo (`[m, m]`) just before the ALSA write call, since the physical USB devices on both branches present as stereo PCMs.

**Why mandatory** (not a fidelity trade-off): the XVF3800's on-chip AEC uses **only the left channel** of its USB-IN as the far-end reference. This is firmware spec, not a tunable — XMOS audio pipeline doc, `fwk_xvf/doc/datasheet/03_audio_pipeline.html`. If the daemon writes true stereo:

```
dongle L = music L          ─►  A10 plays music L acoustically
dongle R = music R          ─►  A10 plays music R acoustically
XVF L (AEC reference) = music L     ◄── what the chip uses
XVF R = music R                     ◄── chip ignores for AEC
microphones hear music L + music R (acoustically summed by the speaker / room)
```

The chip's AEC then tries to cancel an echo whose reference is only half the acoustic signal. Anything that differs between channels — right-channel-only instruments, stereo widening, reverb, inter-channel phase — becomes uncancellable noise. Wake-word performance under loud stereo music degrades unpredictably (worst on stereo-wide pop production; best on near-mono-source spoken radio).

Downmixing in the daemon makes the world consistent:

```
app stereo  ─► daemon downmix ─► mono
mono ─► dongle L = mono, dongle R = mono  (dual-mono)
       ─► XVF  L = mono (AEC ref), XVF R = mono (chip ignores)
A10 plays mono → mic hears mono → chip's reference exactly matches
```

**No subjective fidelity cost** in this deployment: the A10 MkII W is a single-speaker monitor (the "MkII W" is a single full-range driver). There is no stereo image to lose — the speaker has been summing L+R internally (or ignoring R) all along; the user has never heard stereo from it. The change is purely whether the daemon presents a coherent mono reference to the chip or a stereo signal the chip can only partially see.

**Downmix formula:** `out = (L + R) / 2 − 3 dB` (i.e. `out = (L + R) * 0.7071 / 2 ≈ 0.3535 * (L + R)` to a 16-bit signed integer). The −3 dB headroom prevents clipping when L and R are correlated (the common case — most BBC mono content, summed-mono Spotify, etc.). For phase-inverted stereo content (rare and pathological), the downmix attenuates but doesn't clip — acceptable.

**Implementation site:** in the reader thread, immediately after `snd_pcm_readi` returns N stereo frames. The reader produces N mono samples and pushes them onto both output queues. Workers operate on mono internally. Workers convert mono → dual-mono just before `snd_pcm_writei` because both physical devices are stereo PCMs and refusing them stereo data would force an extra ALSA `plug` layer per output for no benefit.

**Calibration aid for D12:** the chip's `AUDIO_MGR_OP_*` configurable output mux exposes the chip-internal AEC reference channel as a tappable signal via `xvf_host`. Phase 4 calibration uses this rather than just external "PCM in vs mic out" measurement — the internal-reference-vs-internal-mic cross-correlation gives the true causal relationship the AEC sees, accounting for the chip's own pipeline delay.

**When stereo could return:**
- The Pi drives a multi-speaker rig (two A10s, one per channel) AND we can feed the XVF3800 a stereo reference signal that matches both acoustic channels. Out of scope until the hardware changes.
- The chip's firmware exposes stereo AEC — not currently the case for `ua-io16-sqr` or `ua-io48-sqr` from XMOS docs.

### D14. Volume control strategy at cutover

Two options; one must be picked before Phase 5 begins (escalated from proposal "Out of scope" per critique):

**Option A — retarget physical volume to the dongle:**
- `resolver_alsa_device: "hw:CARD=Dongle"` (was `hw:CARD=Array`)
- `resolver_alsa_mixer_control: "<whatever amixer enumerates>"` — likely `PCM` or `Headphone`; verified in Phase 2
- Chip volume pinned at 100% (`xvf3800_init_pcm_baseline: 100`) so `AEC_FAR_EXTGAIN` stays at unity and AEC reference matches what the chip thinks it's playing (since chip volume is now decoupled from physical loudness)
- Voice "louder/quieter" → adjusts dongle, physical loudness changes, AEC adapts via its normal echo-path tracking
- Risk: dongle CTL might not have the same range/resolution as the chip's PCM control; might feel different to the user
- Pro: voice volume works on day one of cutover

**Option B — degraded mode, follow-up retarget:**
- `resolver_alsa_device` left at `hw:CARD=Array` (or set to a benign no-op control)
- Voice "louder/quieter" returns a polite "volume not available right now, use the dial on the speaker" TTS response
- Loudness via A10 physical dial only
- Chip volume still pinned at 100% so AEC scaling stays at unity
- Risk: regression in user experience; family complaints
- Pro: cleanly separates volume retarget into its own change without rushing it

**Decision deferred** to Phase 4–Phase 5 transition (after we've seen Option A's interaction with AEC in soak). Default expectation: **Option A** if AEC stability holds with dongle CTL changes during soak; **Option B** if AEC degrades audibly when dongle CTL moves.

## Risks / Trade-offs

**[Risk] Daemon is a single point of failure for ALL satellite audio.**
- Mitigation: `Restart=on-failure` with 5 s backoff; structured logs surface restart events.
- Mitigation: D5 error isolation between workers keeps single-device failures from cascading.
- Acceptance: no worse than the current single-point on `dmix_XVF3800`.

**[Risk] Clock drift between any pair of the three independent clocks (loopback reader, dongle hw, XVF hw) accumulates faster than the chip's adaptive AEC delay tracker can chase.**
- Mitigation: D6 per-output queue-depth control loops with bounded resampler ratio adjustments, applied independently to each output. Neither output drifts unboundedly against the loopback source.
- Mitigation: D12 fixed `delay_ms` ring buffer on the XVF branch preserves the calibrated AEC reference offset; queue jitter stays within bounds the chip's adaptive tracker handles.
- Mitigation: Phase 4 soak is the explicit validation gate (p95 drift < 30 ms over 2 hours).

**[Risk] AEC reference timing misaligned with audible path.**
- Mitigation: D12 per-output `delay_ms` knob calibrated in Phase 4 via click-track procedure.
- Open: whether the chip's adaptive delay tracker can handle dynamic drift in the alignment after calibration is unknown.

**[Risk] A writer container without `--ipc=host` silently creates a duplicate dmix.**
- Mitigation: D8 mandatory audit during Phase 5; `make verify-pi` gains a check that `podman inspect <container> | jq .[0].HostConfig.IpcMode` returns `"host"` for every plug_tee writer.

**[Risk] Dongle re-enumerates with a different card id after a bus rescan or transient drop.**
- Mitigation: D11 udev rule pinning `05ac:110a` to `hw:CARD=Dongle`.

**[Risk] Added latency (~125 ms baseline + per-output delay tuning) breaks a sync-sensitive path.**
- Acceptance: voice-turn UX is gated by orchestrator+LLM. Canned-ack timing is the most sensitive path; +125 ms is below the ~150 ms perceptual threshold.
- Mitigation: re-baseline `latency-observability` metrics post-Phase 5.

**[Risk] librespot continuous device-hold semantics conflict with daemon restart.**
- Mitigation: writes go to `plug_tee` → dmix on aloop. When daemon restarts, dmix buffer drains briefly, librespot xruns once, resumes.
- Open: confirm during Phase 3 instrumentation.

**[Risk] Wake false-reject/false-accept rate regresses under loud playback.**
- Mitigation: Phase 4 acceptance gate explicitly requires no regression vs `wire-xvf3800-mic` task 5.4 baseline.
- Open: if it does regress, the change is rejected and we revert.

**[Risk] Volume regression at cutover.**
- Mitigation: D13 — one of Option A or Option B ships with Phase 5 (not deferred).

**[Trade-off] Daemon ownership of fan-out + resampling means more Rust code we maintain.**
- vs. PipeWire migration: much smaller blast radius; no impact on existing services.
- ~400–600 lines of Rust against a well-trodden `alsa` crate.

## Migration Plan

The proposal's phased rollout is the migration plan. Concretised gates:

| Phase | Gate (verifiable, deploy-blocking) |
|---|---|
| 1 | snd-aloop loaded (`lsmod \| grep snd_aloop`). Two `aplay -D plug_tee /tmp/sine.wav &` concurrently — both exit 0. `arecord -D hw:Loopback,1,0` produces 48 kHz S16_LE stereo PCM matching what was written. Verifies aloop + dmix-on-aloop accepts concurrent writers. Does NOT validate fan-out — that's Phase 2. |
| 2 | udev rule deployed; `cat /proc/asound/cards` after a reboot shows `Dongle` short-id for `05ac:110a`. Daemon container `radiobox-audio-tee.service` is `active`. `aplay -D plug_tee /tmp/sine.wav` produces audible 1 s tone through A10. `cat /proc/asound/Array/pcm0p/sub0/status` while playing shows non-idle (XVF endpoint receiving samples). `xvf_host` reports `AEC_FAR_EXTGAIN` non-zero. |
| 3 | `journalctl -u radiobox-audio-tee.service --output=json --since "5 min ago" \| jq .MESSAGE` returns structured records with at minimum: `xrun_count_dongle`, `xrun_count_xvf`, `buffer_drift_ms`, `period_us_dongle`, `period_us_xvf`, `queue_depth_dongle`, `queue_depth_xvf`, `reopen_events_{dongle,xvf}`. Drift-correction parameters (D6 N, threshold, magnitude) tuned and committed to daemon config. |
| 4 | (a) **Mono downmix verified end-to-end**: write a known 1 kHz burst on stereo L-only (R=0) through `plug_tee`; the XVF3800's internal AEC reference channel (via `AUDIO_MGR_OP_*` mux) captures the L-only signal **attenuated by ~9 dB and present on the reference channel** (i.e. L was downmixed via `(L+R)/(2√2) ≈ 0.354·L` — −6 dB from the (L+R)/2 average where R=0 halves L, plus −3 dB from the 1/√2 headroom factor). Confirms the daemon's downmix is in the path and the chip is using the daemon's mono signal as reference. (b) **AEC alignment calibrated via internal mux** (D12 procedure): captured AEC reference cross-correlates with captured mic feed at causally-valid lag; `xvf_delay_ms` committed to daemon config. (c) **2-hour continuous mpv playback** of Radio 3 through `plug_tee` (test harness, NOT host_vars-repointed). During the run, fire wake-word ("hey jarvis stop") at minutes 5, 30, 60, 120 at conversational volume. (d) **Option-A volume-change test**: at minute 90, while loud audio is playing, step the dongle CTL up by 20 % then back down via `amixer -D hw:CARD=Dongle`, then fire wake-word — wake must still fire and the chip's AEC must re-converge within 2 s. (e) **Acceptance**: zero daemon restarts; per-output queue-depth p95 within ±2 periods of target; AEC-reference-to-mic causal delay stable (no monotonic drift over the run); wake confidence at each test ≥ `wire-xvf3800-mic` task 5.4 baseline; wake false-reject AND false-accept rates against a representative-utterance test set ≤ baseline. (f) Repeat once with Spotify (librespot path) for 30 min to validate the mono-downmix path under stereo-source music. |
| 5 | Volume strategy decided (D13 Option A or B). All writer container Quadlets audited for `--ipc=host`. udev card id reverified. `host_vars/radiobox-pi.yml` five playback knobs to `plug_tee`. `audio-duck-on-wake` verified to duck the dongle path; if not, ships a delta requirement. `make deploy-pi`. Smoke: "play radio 4" audible, "hey jarvis stop" wake fires, voice volume behaviour matches D13 decision. `make verify-pi` green. |

**Rollback at any phase:** D10 procedure. ~5 minutes of operator work end-to-end.

## Open Questions

1. **D13 Option A or B.** Resolved at Phase 4→Phase 5 transition based on observed AEC stability with dongle CTL changes during soak.

2. **`AEC_FAR_EXTGAIN` with disconnected jack.** Validated at Phase 2 gate. If broken, this change is moot — fall back to single-path and refile.

3. **`audio-duck-on-wake` interaction.** Validated at Phase 5 gate. May surface a delta to the `audio-duck-on-wake` capability spec; ship it as part of this change if so.

4. **D12 click-track delay calibration value.** Measured at Phase 4 start. Recorded in Phase 4 acceptance evidence.

5. **D6 per-output control-loop parameters** (N, target queue depth, adjustment magnitude, cap). Measured/tuned at Phase 3 with real playback workloads on the Pi.

6. **UTM mirror policy** — **resolved**: conditional out on UTM. UTM has no XVF3800 and no Apple dongle; a "degenerate one-output daemon" would be a fictional codepath that doesn't exercise either of the daemon's load-bearing concerns (two-clock drift, AEC alignment), making the UTM mirror more misleading than useful. UTM keeps its current `plug_XVF3800` → HDA Intel direct path. The `feedback_pi_mirrors_utm` invariant is preserved at the orchestration/skills layer but does not extend to the audio-tee daemon. Encoded via `audio_tee_enabled: true` on the Pi host_vars and `audio_tee_enabled: false` (default) elsewhere.
