## Context

Today's flow (Pi production + UTM dev):

```
   T_wake              T_speech_end                    T_result_audio
     │                       │                              │
     ▼                       ▼                              ▼
   ┌────┐                ┌─────────────────┐            ┌────────┐
   │boop│                │ aye_alright /   │            │ result │ ── separate
   └────┘                │ right_you_are / │            │ canned │   ALSA sink
                         │ will_do (~720ms)│            │ or piper│
                         └─────────────────┘            └────────┘
                              fires UNCONDITIONALLY     lands whenever
                              from satellite/src/        orchestrator
                              wakeword.py:1343           finishes
```

The ack and the result play on different sinks, so when the orchestrator finishes fast they overlap audibly. When it finishes slow, the ack ends and the user gets dead silence for 1–17 s.

Measured from `journalctl -u radiobox-orchestrator` on the Pi over two days (`orch.recv` start ≈ T_speech_end on Pi because /listen is loopback; `orch.tts.confirm` start ≈ T_result_audio modulo a few ms of LAN round-trip to the satellite):

| Turn type                          | T_result after speech-end | Overlap with 720 ms ack | Silence after ack ends |
|------------------------------------|---------------------------|-------------------------|------------------------|
| `playback-control` regex (pause)   | 405 ms                    | ~300 ms                 | 0                      |
| `bbc` regex (play radio N)         | 515–1280 ms               | 0–200 ms                | 0–600 ms               |
| `bbc` LLM picker (play <show>)     | ~2340 ms                  | 0                       | ~1600 ms               |
| `shopping-list` LLM picker         | ~2810 ms (Piper render)   | 0                       | ~2100 ms               |
| aggregator (LLM fallthrough)       | 5500–17000 ms             | 0                       | 4800–16000 ms          |

Sample is small (≈15 real turns in the window) but the bimodal shape is clear.

Constraints from `CLAUDE.md` and memory:

- Phase 3: Pi mirrors UTM via Podman/Quadlet. Both run the same satellite container, so a single deployment shape applies.
- Single-household, kitchen Pi only. No roaming / multi-site concerns.
- `keep it simple` and `no backward-compat shims` — there are no deployed consumers of the current ack-timing behaviour outside this household.
- The satellite already owns the local-ack ALSA path and the `/play-canned/<id>` and `/say` HTTP handlers — adding the canceller hook stays inside one process.

## Goals / Non-Goals

**Goals:**
- Eliminate the audible overlap between the speech ack and a fast canned result.
- Eliminate the "is it working?" silence on slow turns by giving immediate speech-end feedback that doesn't itself become the overlap problem.
- Keep all timing knobs in config so we can iterate on the Pi without redeploys.
- Preserve the existing `[acks]` WAVs and Piper voice — no re-bake required for the speech ack.

**Non-Goals:**
- Reducing aggregator-fallthrough latency (the latency thread closed per `project_latency_observability` — gemma4:e4b stays).
- Cancelling a speech ack mid-playback. This change defers the ack and cancels it *before fire*; once it has started playing, it plays to completion. Mid-playback cancellation is a tunable to revisit if real-world turns show ack-fires-just-before-result clusters at the boundary.
- Changing the wake boop or the orchestrator's confirmation dispatch path.
- Adding any new external dependency. Tick generation uses `numpy` + `scipy.io.wavfile` (already in the satellite image) the same way `gen-boop.py` does.

## Decisions

### 1. Tick is a non-speech cue, not a short speech ack

**What:** Replace the upfront speech ack with an ~80 ms non-speech tick at speech-end.

**Why over alternatives:**
- *Short speech ack ("mm")*: would still be voice and still overlap-prone with the result; the voice-on-voice collision was the original bug.
- *No tick at all, just silence*: silence on fast turns is fine (result lands in ≤1.3 s), but silence on LLM turns (≥1.5 s with no cue) is the "is it working?" complaint we're trying to fix. The tick gives an immediate "got it" without committing to a length the result might collide with.
- *Move the boop from wake to speech-end*: loses the wake-heard feedback the user has trained on; not worth the relearning.

Tick is short enough that even a same-instant canned result cannot collide audibly — at 80 ms, the tick is finished before the satellite's HTTP handler has even parsed the `/play-canned/` request.

### 2. Tick must be sonically distinct from boop — hard constraint

**What:** Tick has a different pitch contour, envelope, and timbre from boop.

**Why:** The user-reported failure case:

```
"hey jarvis stop"  →  [boop]  →  (capture_after_boop bails)
                                    │
                                    ▼
                       "stop"      →  [???]  →  "Stopped"
```

If the post-utterance cue sounds like the boop, the user does a subliminal "wait, did I get re-woken?" double-take. The cost compounds because this scenario happens on the very turns the user is already frustrated with.

**Tick waveform brief** (binding spec, not suggestion):

| Property                | Boop (existing) | Tick (new) |
|-------------------------|-----------------|------------|
| Duration                | ~180 ms         | ~80 ms     |
| Pitch contour           | Rising          | Falling    |
| Envelope                | Sustained sine  | Percussive, fast decay (e²/decay) |
| Centre frequency offset | baseline        | ≥ 200 Hz lower than boop's centre |
| Default amplitude       | baseline        | baseline − 3 dB |

The 3 dB attenuation makes the tick feel like a confirmation rather than a second announcement. Volume is tunable via `RADIOBOX_TICK_VOLUME_DB`.

This convention mirrors how Siri and Alexa distinguish their start/end chirps and exists because the confusion failure mode is universal, not Radiobox-specific.

### 3. Deferred ack fires at speech-end + grace_ms, default 1500 ms

**What:** Schedule `aye_alright` / `right_you_are` / `will_do` at speech-end + 1500 ms. If a result-bearing dispatch (`/play-canned/<id>` or `/say`) arrives first, cancel the pending fire.

**Why 1500 ms:**

```
   fast canned regex turns observed:  405, 515, 934, 1181, 1280 ms
                                            ▲
                                            │
                  P50 ≈ 940ms, P95 ≈ 1280ms │
                                            │
                                grace ──────┴── 1500 ms (P95 + 17%
                                                   headroom)
   medium LLM turns:    ~2340, ~2810 ms
                                ▲
                                │
                                deferred ack fires before these land
                                → user gets "Aye, alright" → result
                                  with ≤1.3 s further wait
```

Picking the threshold above the observed fast-canned P95 means the deferred ack effectively never fires on a regex-claim turn — eliminating the overlap bug as a structural property, not a probabilistic one. The 17% headroom absorbs ASR jitter and the long-tail of fast-canned variance we did not capture in the two-day window.

**Why over alternatives:**
- *Cancel-on-overlap (fire immediately, stop mid-playback when result arrives)*: leaves the ack chopped mid-syllable on fast turns. Sounds worse than overlap and creates a "min-floor" tuning rabbit hole.
- *Fixed delay of 700 ms (ack duration)*: borderline collisions with the slowest fast-canned bucket (1280 ms). The fix needs to be structural.
- *Adaptive grace from per-skill telemetry*: fancier than needed at this scale; the satellite has no notion of which skill will handle the turn.

`RADIOBOX_ACK_GRACE_MS` is the tunable.

### 4. Cancellation happens pre-fire only (Decision 2-of-2 on ack lifecycle)

**What:** A pending ack is cancellable any time before its timer fires. Once it has started playing, it plays through. No mid-playback stop.

**Why:** Simpler control flow (no in-flight audio handle to thread through the HTTP handlers), no audible click/chop artifact from a mid-playback stop, and the +1500 ms threshold makes the "ack just fired, then result lands 200 ms later" case rare enough to defer the optimisation. If the post-deploy logs show a cluster of "ack fired in (grace, grace + ack_duration)" with a result landing inside the ack window, we can revisit by lifting the mid-playback-stop story from the existing `/chime/stop` precedent.

### 5. Suppression rules for the tick

Tick fires only on the main `wake.capture` → speech-end branch. Explicit non-fire branches:

1. **`wake.capture_after_boop`** — the boop already provided the "I'm listening" feedback for this branch (the existing speech-ack suppression at [satellite/src/wakeword.py:1310-1317](satellite/src/wakeword.py#L1310-L1317) sets the precedent and the comment there is essentially the rationale for this rule).
2. **`wake.no_speech_bailed` / `wake.no_speech_after_boop`** — no speech was captured, nothing to acknowledge.

These are conservative; the deferred ack inherits the same suppression. A "nothing happened" turn produces zero cues after the boop.

### 6. New asset: `sounds/canned/tick.wav` under `[cues]`

**What:** Add `tick = "Tick."` to the `[cues]` section of `sounds/canned/manifest.toml` (text is for human-reader documentation only, not used at runtime — same convention as `boop`). Generator script at `scripts/gen-tick.py`. `scripts/bake-canned.sh` already skips the `[cues]` section so the committed tone WAV is preserved.

**Why this slot:** `[cues]` is the existing section for non-Piper cue assets and is already excluded from the Piper bake. Putting the tick anywhere else would either (a) try to Piper-render it, or (b) require new bake-script logic. The `[cues]` slot is the lowest-friction option that matches existing convention.

### 7. Config surface

Three env vars, all read at satellite startup:

| Env var                       | Default | Purpose |
|-------------------------------|---------|---------|
| `RADIOBOX_ACK_GRACE_MS`       | 1500    | Delay before the deferred speech ack fires. |
| `RADIOBOX_TICK_ENABLED`       | true    | Master kill-switch for the tick (in case a user really hates it). |
| `RADIOBOX_TICK_VOLUME_DB`     | 0       | dB gain (positive louder, negative quieter) applied at playback time, relative to the tick's baked level. |

No corresponding `RADIOBOX_ACK_*` enable/disable flag — the speech ack itself is unconditional (when it fires, it fires); only its scheduling changes. If we ever need to kill it entirely, that becomes a future tunable.

## Risks / Trade-offs

- **Risk: the +1500 ms threshold is wrong because the two-day sample missed slow fast-canned turns** → Mitigation: pull a wider sample (`journalctl --since "2 weeks ago"`) and re-pick before merge; the threshold is config so a wrong default is recoverable without a re-deploy.
- **Risk: pre-fire-only cancellation produces overlap in the (grace, grace + ack_duration) window** → Mitigation: telemetry event `ack.fired_then_result_inside_window` so we can quantify this post-deploy; design Decision 4 explicitly leaves mid-playback-stop as a future fold from the `/chime/stop` precedent.
- **Risk: tick sound is still confusable with boop in practice** → Mitigation: ship the waveform brief in Decision 2 as binding; reviewer pulls both WAVs in Audacity and visually confirms different spectrograms before merge.
- **Risk: the tick suppression rule on `wake.capture_after_boop` removes the only feedback on that branch** → Accepted: that branch's only cue today is also nothing (current ack-suppression precedent), and the result still plays on success. We are not making this branch worse.
- **Trade: deferred ack means LLM turns now have 1500 ms of silence after the tick before the ack** → Accepted: 1500 ms of silence after a clear "got it" tick is much less alarming than 1500 ms after nothing. The user's "is it working?" complaint was about the post-ack silence on the existing model (1.6–17 s), which this design shortens dramatically by moving the ack later in the timeline.
- **Trade: no orchestrator visibility into ack/tick events** → Accepted: stays satellite-internal. If we ever need cross-process turn timelines, the existing `radiobox.span` schema can pick them up later without contract changes.

## Migration Plan

This is a behavioural change to the satellite container, deployed identically to Pi and UTM.

1. **Build the tick asset offline.** `python scripts/gen-tick.py sounds/canned/tick.wav` produces the WAV. Commit it. No bake-canned regeneration needed.
2. **Update `sounds/canned/manifest.toml`** — add `tick = "Tick."` under `[cues]`.
3. **Update `satellite/src/wakeword.py`** — `play_tick()`, deferred-ack scheduler with cancellation, suppression branches, env-var reads. Tests in `satellite/tests/` updated in lockstep (TDD per the project bug-fix convention in `CLAUDE.md`).
4. **Deploy to UTM first** via `make deploy-utm`. Validate by ear: pause/resume, play radio 4, ask a weather question (LLM), and a deliberate aggregator-fallthrough utterance. Confirm tick fires on each, ack fires only on the LLM ones.
5. **Validate cancellation** by checking that no `aye_alright.wav` plays during a `playback-control` regex turn.
6. **Deploy to Pi** via the standard Pi deployment path once UTM is clean.
7. **Bust the Ansible fact cache** per `feedback_ansible_fact_cache_image_tag` so the rebuilt image is actually picked up.

**Rollback:** revert the change; redeploy. The current `play_canned_ack()` behaviour returns. Tick asset can stay on disk (unused).

## Open Questions

- **Should the deferred ack be randomised the same way today's `play_canned_ack()` is?** Today it picks one of three phrases at random. The deferred ack should preserve that — variety is part of why the system feels less robotic. Confirming this is the intended preserved behaviour, not a regression.
- **Is `radiobox.span` the right place to emit a `satellite.ack.scheduled` / `satellite.ack.cancelled` / `satellite.ack.fired` event trio for post-deploy threshold tuning?** Leaning yes — same shape as existing `wake.capture` / `wake.dispatch` events — but worth a sanity check from whoever last touched the span schema.
- **`wake.no_speech_bailed` for the tick** — is there a separate "user spoke but the WAV failed to upload" branch worth treating distinctly? Pi logs show `dispatch` failures (HTTP 500 from orchestrator). Today these get the ack. With this design they would get the tick but not the ack (since no result arrives in 1500 ms and no `/play-canned` cancels). That's probably the right behaviour but worth confirming.
- **Satellite has no `/say` endpoint to hook for cancellation (confirmed during apply).** The satellite's loopback HTTP server (`run_health_server` in `satellite/src/wakeword.py`) exposes `/health`, `/chime/start|stop|duck|restore`, and `/play-canned/<id>` — there is no `/say` handler. Piper-rendered confirmations are produced by the orchestrator and posted to a separate TTS sink (the `tts` container), bypassing the satellite entirely. **Consequence:** the deferred ack will NOT be cancelled by a Piper TTS confirmation; for slow LLM turns whose confirmation goes through Piper rather than a `/play-canned/<id>` short-circuit, the deferred ack fires and the Piper "I've added milk to the list" lands a moment later. That's actually the desired UX (the ack masks Piper render latency) — but on a turn where Piper is unusually fast (<+grace_ms), the ack would briefly overlap with the Piper output on a different sink (same audible-overlap failure mode the old eager ack had on canned). When the Piper path is consolidated through the satellite (or the orchestrator gains a way to notify the satellite "result imminent, cancel the ack"), revisit this.
