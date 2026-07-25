# Decompose oversized source files (>400 lines) to restore qwen-implementer eligibility

Status: needs-triage
Reported: 2026-07-25
Reporter: mazda (from a source-file line-count audit)

## Why this exists

The scratch-loop routes mechanical apply-style work to the **qwen-implementer
agent** (free, local). Per `.claude/skills/scratch-loop/SKILL.md:38`, that agent
has a hard bound:

> no surgical edits inside files over ~400 lines (its one hard failure was a
> timeout mid-edit in a ~700-line file; greenfield tests/modules of any size are
> fine).

An audit found **94 files over 400 lines**, ~60 of them production source. Every
one of those is a file the scratch-loop currently **cannot** route to qwen for a
bug-fix or tweak — it must fall back to a paid model or fail mid-edit. Shrinking
the worst offenders below ~400 lines widens the set of issues the free agent can
land unattended, and improves navigability for humans and graphify alike.

Note the bound is about *surgical edits into existing files*, not total LOC, so
the goal is **seam-based extraction** (move cohesive concerns into new modules),
not line-golfing. New extracted modules are greenfield and unconstrained.

## Scope

In-scope: production source files (`crates/*/src`, `resolver/src`,
`satellite/src`, `airplay/src`, `tts/src`). Out-of-scope for now: test files,
`examples/`, `spike/`, and `scripts/spikes/` — qexempts greenfield tests, and
these are rarely qwen edit targets. Track those separately if they become a
routing problem.

## Priority 1 — extreme outliers (>1500 lines)

These are the highest-value and each has clear internal seams already visible.

### `satellite/src/wakeword.py` — 3356
Not one concern; it's the whole satellite audio stack in one module. Candidate
extractions (each is a cohesive cluster of existing free functions/classes):
- **`audio_playback.py`** — `_pwplay_command`, `_run_playback_command`,
  `_play_wav_blocking`, `stop_result_playback`, `_ResultSuperseded`.
- **`canned.py`** — `load_canned_manifest`, `_build_canned_by_id`,
  `play_canned_by_id`, `_select_ack_path`, `play_late_boop`,
  `play_didnt_catch_that`.
- **`chime.py`** — `_resolve_chime_path`, `_play_chime_via_sounddevice`,
  `_write_chime_with_lead_in`, `_play_chime_via_aplay`, `_warmup_lead_in_pcm`.
- **`warmup.py`** — `start_warmup`, `stop_warmup`, `_reap_warmup`,
  `warmup_gate_wait_ns`, epoch accessors.
- **`follow_up.py`** — `FollowUpSignal`, `parse_follow_up_signal`, `FollowUpArm`,
  `arm_follow_up`, `take_pending_follow_up`, `follow_up_arm_superseded`.
- **`config.py`** — `Config`, `load_config`, `_non_negative_int/_float`, `_bool`.
- **`capture.py`** — `alsa_frames`, `fixture_frames`, `flush_capture_queue`,
  `_AecResidualAccumulator`, `residual_rms_dbfs`, resample helpers.
Leaves `wakeword.py` as the detection loop + dispatch. Target: each new module
<400; core loop <400. Big test surface (`satellite/tests/test_wakeword_*`)
already exists — extraction should keep imports stable via re-export shims if
tests reach in by module path.

### `resolver/src/playback.ts` — 2039
Three self-contained subsystems inside one file:
- **`watchdog.ts`** — `evaluateWatchdogTick`, `WatchdogTracker/Decision/
  Observation`, respawn span emitters, timer start/stop, `readStallThresholdMs`.
- **`liveShim.ts`** — `isLiveShimUrl`, `masterUrlContentRef`,
  `maybeTriggerLiveShimReopen`, `seekLiveEdgeBody`, `shimToMasterInlineBody`,
  `swapMasterToShimAndSeekBody`, `performLiveShimReopen`, `probeMasterReachable`.
- **`mpvIpc.ts`** — `parseMpvMessages`, `handleMpvEvent`, `handlePropertyChange`,
  `handlePause/Idle/PlaybackTimeChange`, IPC settle/reject, `buildMpvArgs`,
  `build{Pause,Unpause}IpcCommands`.
Leaves `playback.ts` holding `PlaybackState` types + the public play/stop API.
Keep the `__*ForTests` hooks exported from wherever their target moves.

### orchestrator skills (`weather.rs` 1867, `waste_collection.rs` 1820,
`spotify.rs` 1701, `control_lights/mod.rs` 1503)
The codebase already uses the `skills/<name>/mod.rs + submodules` pattern
(`control_lights/`, `maths/`, `playback_control/`). Apply it to the single-file
skills: convert `skills/weather.rs` → `skills/weather/{mod,format,dispatch}.rs`
etc. Natural seams per skill: LLM-facing tool defs / scoped prompt, request
dispatch + envelope building, and response formatting. `control_lights/mod.rs`
is already a dir — split its 1503-line `mod.rs` by pushing dispatch and
formatting into sibling files (`hue.rs`/`colour.rs` already exist alongside it).

## Priority 2 — 700–1500 lines (~20 files)

Same seam-extraction approach, lower urgency. Notable clusters:
- **Spotify**: `spotify/{playback,search,episodes,token}.rs`, `skills/spotify.rs`
  — a coherent group; a single decomposition pass could rework the boundary
  (search vs playback vs episode listing) rather than shrinking each in place.
- **Timer**: `timer/service.rs` (1343), `skills/timer.rs` (913) — see the
  existing `.scratch/timer-improvements/` issues; fold the split into that work
  rather than duplicating.
- **Maths**: `skills/maths/{parser,skill,units}.rs` — parser at 1152 is a
  grammar; splitting by production group is natural.
- Others: `conversation.rs` (1315), `skill_prompts.rs` (1232),
  `weather_client.rs` (1182), `playback_ops/seek_relative.rs` (951),
  `confirmation.rs` (866), `follow_up.rs` (861), `server.rs` (858),
  `radiobox-voice/src/{tools,ollama}.rs`.

## Priority 3 — 400–700 lines (~30 files)

Marginally over the bound. Many will drop under 400 for free as shared helpers
move out during P1/P2. Re-run the audit after P1/P2 before touching these
individually — don't churn files that a dependency extraction will fix anyway.

## Approach / guardrails

1. **Seam extraction, not line-golfing.** Move whole cohesive units into new
   files; don't compress logic to hit a number.
2. **One file (or one skill) per change**, TDD per `CLAUDE.md`: the existing test
   suite is the safety net — extraction must be behaviour-preserving and green
   under `make test-local` before/after.
3. **Preserve public + test-facing surface.** Keep `pub`/`export`/`__forTests`
   symbols reachable at their old paths (re-export shims) so callers and tests
   don't churn in the same diff.
4. **Re-run the audit + `graphify update .`** after each priority tier; measure
   how many production files dropped below 400 (the real success metric).
5. These are structural moves with design judgement (where the seams go), so the
   decomposition *proposals* are `ready-for-human` / promotion candidates; only
   the resulting mechanical follow-ups are qwen-eligible.

## Success metric

Production source files >400 lines: **~60 → target <20**, with all four
>1500-line outliers eliminated. Each eliminated file is new territory the
scratch-loop's free agent can service unattended.

## Open questions for triage

- Promote the P1 outliers straight to an OpenSpec change (structural, needs a
  design doc for the seam boundaries), or run them as standalone cleanup diffs?
- Fold the timer + spotify entries into their existing `.scratch/` threads, or
  keep this as the single tracking issue for the line-limit motivation?
- Is <400 the right target, or should we aim lower (e.g. <300) to leave headroom
  before files creep back over the bound?

## Audit data

Full 94-file list (production + tests) captured in the audit run on 2026-07-25;
reproduce with:

```
find . -type f \( -name '*.rs' -o -name '*.ts' -o -name '*.py' \) \
  -not -path './target/*' -not -path '*/node_modules/*' -not -path './.git/*' \
  | xargs wc -l | awk '$1 > 400 && $2 != "total"' | sort -rn
```
