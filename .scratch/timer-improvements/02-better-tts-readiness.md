# Better-TTS readiness: single TTS seam + the canned re-bake story

Status: ready-for-human (deferred 2026-09-21, Maz — sequenced BEHIND `m5-ultra-studio-upgrade/01`: the engine choice is likely a streaming TTS model served from the new Mac Studio, where the GPU headroom allows something far more sophisticated than the Pi-local Piper; revisit when the Ultra arrives)
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

Depends on: [01-canned-ack-dead-path](../archive/timer-improvements/01-canned-ack-dead-path.md)
— now FIXED + archived, so exactly one confirmation seam remains to change.

## What

Prep + guard-rails for swapping the TTS engine (replacing/upgrading the
Piper container). The engine choice itself is a user decision; this issue
captures what the codebase needs regardless of which engine wins.

## Current seams (good news)

- `TtsClient` (`crates/radiobox-orchestrator/src/tts.rs`) is a thin HTTP
  client to the Piper container's `/speak` — a new engine slots in behind
  the same API (new service implementing `/speak` + `/health`), zero
  orchestrator changes in the best case.
- `dispatch_confirmation` (`src/confirmation.rs:138`) is the single
  decision point for canned-vs-live speech (after issue 01).
- Specs: `openspec/specs/tts-packaging/spec.md`,
  `openspec/specs/spoken-response/spec.md` will need deltas.

## Traps to design around

1. **Vocal-identity / canned re-bake.** The 115+ canned WAVs
   (`sounds/canned/manifest.toml`, baked via `make canned` /
   `scripts/bake-canned.sh`) were generated with the current Piper voice
   *specifically* so canned and live speech sound identical
   (voice-timers design Decision 6). A new voice **requires re-baking the
   entire canned set in the same change**, or every turn will mix two
   voices. Nothing automated catches this — the drift test checks ids,
   not voice. Add the re-bake to the change's task list explicitly.
2. **Supersede gate must survive.** The orchestrator-side Piper gate
   (`confirmation.rs:38-46`, design Decision 7) exists because live prose
   never routes through the satellite, so the satellite cannot epoch-gate
   it. Any new engine — *especially streaming TTS* — must keep an
   equivalent pre-synthesis (and ideally mid-stream) supersede check, or
   barge-in turns will talk over each other.
3. **`cancel_ack` suppression.** `speak_for_voice` fires a best-effort
   satellite `/cancel-ack` before Piper speaks (confirmation.rs:53-69).
   The new path needs the same, or the deferred ack collides with prose.
4. **Timeout budget.** `tts_timeout_secs` (default 5 s) and the
   `WARM_INTERVAL` warm-tick pattern in `server.rs` assume a resident
   local model; a heavier engine may need its own warm strategy.

## Decision to make deliberately

If the new TTS first-token latency is low enough, the canned-WAV layer
arguably shrinks to latency-critical cues only (tick, boop). Multi-timer
pushes the same direction — labelled announcements ("your pasta timer is
done") can't be enumerated at bake time. Decide: keep canned as an
optimisation with automatic TTS fallback (the issue-01 enum makes this
free), or retire most of it. Recommendation: keep the enum + fallback,
let usage decide.

## Promotion

This should become an OpenSpec change (`/opsx:propose better-tts` or
similar) once the engine is chosen; carry this file's trap list into the
design doc.

## Discovered during issue 01 (2026-07-07)

Issue 01 landed the single confirmation seam this change assumed: every
router surface — `/listen`, `/say`, AND `/whatsapp/inbound` — now speaks a
skill's ack through `dispatch_confirmation_hinted(&Confirmation)` (canned-WAV
via `/play-canned/<id>`, Piper fallback). The old parallel path
(`maybe_speak_tts_fallback` reading `canned_ack`/`tts_fallback_phrase`) is
deleted. So "single TTS seam to change" is now literally one function
(`confirmation.rs`). Note the WhatsApp path previously fanned out prose from
the dead `tts_fallback_phrase` field; it now fans out `Confirmation.text` —
factor that into the better-TTS prose story.


## Comments

- 2026-09-21 (Maz, via scratch-loop): put this behind the Mac Studio (M5 Ultra)
  upgrade. Intent: move TTS off the Pi to a streaming model on the Studio.
  **The network hop is not the concern** — measured Pi → Studio over the
  kitchen WiFi (2026-09-21, ICMP blocked so HTTP): GET round trip 6–25 ms
  typical (one cold-connect outlier 216 ms); 64 KB POST (~2 s of 16 kHz audio)
  55–86 ms. That is inside any human-noticeable budget, so the design centre
  is (a) the model's first-token time on the Studio, (b) the mid-stream
  supersede gate for barge-in, (c) the canned re-bake in the same change.
  Keep-vs-retire canned gets decided with the measured first-token time.
