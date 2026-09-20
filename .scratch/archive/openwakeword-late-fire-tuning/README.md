# OpenWakeWord late-fire tuning — reduce post-wake preroll dependence

Status: wontfix (closed 2026-09-20 — wake-to-fire gap p50 239 ms measured in prod, nothing to tune)

## What

OpenWakeWord (default `hey_jarvis` model) fires the detection event
AFTER the wake phrase audio ends — typically 50-300 ms after the
final phoneme, sometimes considerably later in noisy rooms. Observed
range 96-700 ms on UTM/Pi (2026-05-12) for "hey jarvis stop".

This late-fire variance is why the `unified-barge-in` change shipped
a "preroll-rescue" path. A wake model that fires within ~50 ms of
phrase end would let the live capture catch the command directly,
which simplifies dispatch and reduces preroll-bleed dependence.

## Why this matters

1. **Simpler dispatch**: a tighter wake model could let paths 2+3 of
   the dispatch loop collapse further (the wake-loop dispatch-path
   refactor already shipped 2026-06-18, collapsing 4 paths to 2 once
   XVF3800 AEC landed).
2. **Better far-field**: late firing is worse at low SNR. A better
   model = more reliable trigger across the room.
3. **Lower wake-to-confirm latency**: every ms of detect latency is
   a ms shaved off "wake → confirmation".
4. **Fewer false fires during music playback**: already observed.

## Why this is "do later", not "do now"

Two reasons to hold:

1. **No data yet.** The 96-700 ms range above is from a handful of
   manual UTM activations. We need the distribution from real use
   before deciding whether the median justifies any action — let
   alone which action. The instrumentation that unblocks this shipped
   (gap span via `archive/2026-06-06-deploy-reliability-and-wake-gap-quick-wins`).
   A week of activations might say "median 60 ms, nothing to do" and
   this issue gets closed.

2. **The dispatch refactor doesn't need this.** The four-paths
   collapse is gated on AEC (Slice 9 / XVF3800), not on wake model.
   Even with a perfect wake detector, the refactor waits for the
   hardware. A better wake model lets *more* of the refactor land
   (path 2 can fully retire), but isn't on the critical path for any
   of it.

So the right sequencing is: instrument → measure → finish
unified-barge-in → land XVF3800 → re-evaluate this issue with both
the gap data and the AEC behavior in hand.

## Investigation paths (when data justifies)

### A. Threshold tuning (cheapest, reversible)

Today: `RADIOBOX_WAKE_CONFIDENCE=0.5` (default). Lower fires sooner
but adds false positives; higher fires later but more reliably.
Sweep 0.3-0.7 with a small fixed-utterance corpus and measure
(a) detect-to-phrase-end-ms and (b) false-positive rate over N
minutes of music playback. Pick the knee.

### B. Custom OWW model on the user's voice in the room (highest leverage)

OpenWakeWord supports custom training via
https://github.com/dscripka/openWakeWord. A few hundred recorded
samples + augmentation typically produces a model that out-performs
the community version for that user.

Single-user device + single room + a wake phrase said daily is the
textbook "personal model wins" scenario. It targets late-fire,
false-fires-during-music, and far-field SNR simultaneously — three
independent benefits from one piece of work.

Cost: sample-collection session (~30 min) + training (overnight on
laptop, faster on Studio).

### C. Switch wake detector entirely

Picovoice Porcupine, Sherpa-ONNX KWS, or homegrown. Only justified
if A and B both fall short AND the data shows the gap is inherent
to OWW's architecture rather than its training data.

Sherpa-ONNX is the most interesting candidate here because its
decoder can fire on partial-phrase match (earlier than a
sliding-window classifier). But it's heavier compute and a bigger
surgery — not the first choice.

## My take

**B is the lurking favourite.** A custom OWW model on Mazda's voice
in the actual room is the highest-leverage option available, and
the cost is genuinely small (one recording session + an overnight
train). It would likely make A and C unnecessary.

**A is the cheap warm-up.** Worth a sweep first just because it's
free, and the data is informative even if the knee turns out to be
0.5 (i.e. confirms the current default).

**C** is what the earlier "swap to Rustpotter / Sherpa / LiveKit"
prompt was reaching for, but the framing was wrong — the wins those
crates offer are mostly on axes that don't bite us (binary size,
GIL, GC). If we end up here, the right question is "do we want
open-vocab KWS or earlier-fire decoding" — a *capability* decision,
not a runtime decision.

## Related

- wake-to-command-gap instrumentation — SHIPPED (`archive/2026-06-06-deploy-reliability-and-wake-gap-quick-wins`); was the unblocker for this
- wake-loop dispatch-path refactor — SHIPPED 2026-06-18 (4→2 paths); downstream beneficiary
- [../wake-to-confirmation-latency-observability/](../wake-to-confirmation-latency-observability/) — overlapping measurement family
- [../preroll-radio-bleed-needs-aec/](../preroll-radio-bleed-needs-aec/) — AEC dependency for the dispatch-paths collapse

## Comments

**2026-09-13 (Claude, triage sweep):** `wake_to_command_gap_ms` over the last 30 days on the Pi, n = 469 spans:
**p10 67 ms, p50 239 ms, p90 3.1 s, p95 4.5 s** (min 1 ms, max 7.9 s). The
median is well inside the ASR preroll, the tail is the "Hey Jarvis … pause"
population (handled by the after-boop window, `archive/boop-then-nothing-listens`),
and only ~10 % of turns have the command starting within 67 ms of the detect —
the region where a late fire could eat the command onset. Separately, the
2026-08-30 offline sweep (`wake-false-activation-reduction/01`) found that
`patience` — the knob that interacts with late-fire — is not worth its 160 ms.
Recommendation: close; the wake-model swap (path B/C) stays a non-goal until
there is a symptom.

- 2026-09-20 (Maz, via Claude): **closed as `wontfix`** per the 2026-09-13 recommendation; wake-to-fire gap p50 239 ms measured in prod, nothing to tune. Archived to `.scratch/archive/openwakeword-late-fire-tuning/`.
