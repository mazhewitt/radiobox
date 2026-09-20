# `/listen` is audio-only; ASR location worth revisiting

Status: wontfix (closed 2026-09-20 — no second consumer for a /listen transcript override in four months; /say covers transcript-driven tests)
Resolved: 2026-05-18 — `openspec/changes/remove-voice-intent-audio-path/` locked the architecture: `/listen` is always WAV-in, ASR-first, transcript-routed. The audio path to gemma is gone. The orthogonal concern raised here — a `/say`-equivalent transcript-injection shape on `/listen` for tests that want to bypass ASR — is unaddressed; the workaround for now is `/say` for transcript-driven tests, `/listen` for the WAV-bearing wakeword path.
Reported: 2026-05-13
Reporter: mazda (surfaced by claude during weather-skill §2.6 attempt)

## What

[`POST /listen`](../../crates/radiobox-orchestrator/src/http.rs)
accepts only these multipart fields:

```
file, source, capture_ms, wake_confidence, wake_model
```

There is no `transcript`/`asr`/`text` override. The endpoint runs ASR
on the `file` bytes unconditionally (when `asr_enabled`) and the
resulting transcript flows into the skills router.

This blocks a class of tests — anything that wants to drive `/listen`
with a known transcript without recording a real WAV for it. The
immediate trigger was §2.6 in the weather-skill change ("wake-phrase
strip × weather"), which deferred for exactly this reason:

> §2.6 (wake-phrase strip × weather via POST /listen) needs a
> transcript-injection path that does not currently exist —
> `multipart_listen_request` is audio-only and there is no ASR-bypass
> shape.

## The broader architectural question

The testability problem is downstream of a design choice: ASR lives
**inside the orchestrator's `/listen` handler**. Other options:

1. **ASR on the satellite (Pi).** Device transcribes locally, sends
   `{transcript, wav}` to the orchestrator. `/listen` becomes a
   text-plus-audio endpoint; orchestrator only runs ASR as a fallback
   if the satellite didn't transcribe. Test injection is trivial — pass
   a transcript without audio.
2. **ASR as a separate orchestrator-side service.** Single endpoint
   (`/asr/transcribe`) that both `/listen` and any future caller can
   use. `/listen` still takes audio but calls out to the ASR service
   rather than embedding it. Tests stub the ASR service URL.
3. **`/listen` accepts an optional `transcript` override.** Minimal
   change. Tests pass `transcript=...` and skip ASR entirely. Production
   path unchanged.

The narrow problem (testability) is solved by option 3 with the least
code. The broader question is whether 1 or 2 is the right long-term
home for ASR.

### Reasons to consider moving ASR off the orchestrator

- **Container resource shape.** Whisper-MLX wants the host's Neural
  Engine on the Mac Studio path, but the orchestrator runs in
  Podman/Quadlet on Lima/Pi. Today ASR runs as a separate process
  (`macstudio_asr_server`) and the orchestrator clients into it — so
  ASR is *already* a separate service. `/listen` calling out to it
  rather than wrapping it would just make the boundary explicit and
  testable.
- **Pi vs Mac Studio placement.** ASR currently runs on the Mac Studio
  (see [`reference_mac_studio`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/reference_mac_studio.md)).
  The orchestrator runs on the Pi. Every `/listen` call to the
  orchestrator already crosses the LAN to ASR. The fact that ASR is
  *called from* `/listen` rather than *parallel to* `/listen` doesn't
  change the network topology; it just hides the seam from tests.
- **Wake-word loop.** The satellite already runs OpenWakeWord locally
  and does preroll buffering. Adding local ASR on the satellite
  (Pi/satellite same hardware) would unify the audio path and let the
  orchestrator be transcript-first. (The wake-loop dispatch-path
  refactor that reshaped this loop shipped 2026-06-18, 4→2 paths.)

### Reasons against moving ASR

- The current shape works. Whisper-MLX on the Mac Studio is fast and
  accurate (8.63% WER per
  [`project_followup_asr_pivot`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_asr_pivot.md)).
- Splitting ASR off as a "real" service adds container surface that
  doesn't earn its keep until there's a second consumer.
- The Pi doesn't have the compute headroom to run whisper-MLX itself;
  the Mac Studio dependency is structural.

## Recommended next step

Don't conflate the testability fix with the architectural question.
Do them in order:

1. **Now (small):** Add an optional `transcript` multipart field to
   `/listen` that bypasses ASR when present. Gates this on a config
   flag (`asr_test_bypass_enabled`, default false) so production can't
   accept text-spoofed wake events. This unblocks §2.6 and any
   future skill-routing tests.
2. **Later (design exercise):** Decide whether ASR should be a first-
   class separate service. The trigger for that decision is a real
   need — a second ASR consumer (e.g. a transcription-only API for
   recorded clips), or a deployment scenario where the satellite
   needs to work without the Mac Studio. Until then, the
   call-out-from-`/listen` shape is fine.

## Acceptance (when promoted)

- An OpenSpec change is created when the test-bypass field is needed
  by enough tests to earn the production change (today: §2.6 is the
  only known consumer). One test isn't enough; bundle this with the
  next batch of `/listen` test work.
- The architectural decision is a separate exercise. Don't promote
  this issue *as that decision* — promote it as the testability fix
  and file a follow-up ADR for the architecture question if/when it
  matters.

## Related

- Weather pivot that deferred §2.6: [openspec/changes/2026-05-13-weather-skill/tasks.md](../../openspec/changes/2026-05-13-weather-skill/tasks.md)
- ASR pick rationale: [`project_followup_asr_pivot`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_asr_pivot.md)
- Mac Studio is ASR host today: [`reference_mac_studio`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/reference_mac_studio.md)
- Mac Studio Ollama auto-start gap (same host class issue): [`project_followup_ollama_macstudio_autostart`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_ollama_macstudio_autostart.md)
- Wake loop dispatch paths (related architectural cleanup): the wake-loop dispatch-path refactor SHIPPED 2026-06-18 (4→2 paths)

## Comments

- 2026-09-20 (Maz, via Claude): **closed as `wontfix`** per the 2026-09-13 recommendation; no second consumer for a /listen transcript override in four months; /say covers transcript-driven tests. Archived to `.scratch/archive/listen-text-input-and-asr-placement/`.
