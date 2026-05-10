## Why

After "play Radio 4" and "add X to the shopping list", the next-most-asked utterance for a kitchen voice device is "set a timer for 10 minutes". The HA community converged on handling timers with a deterministic pre-parser *before* the LLM, because timers are closed-form, latency-critical, and LLMs occasionally mis-parse or refuse them (we already see refusal on audio inputs with gemma4:e4b — `project_voice_audio_refusal` memory). Routing timers through gemma also inherits cold-start latency (`feedback_ranker_cold_start_timeout`), which is worst on the most time-sensitive command class.

A pure pre-parser in the Rust orchestrator gives instant response, no refusals, works offline if Ollama is down, and is genuinely simple — a small grammar and a state machine.

## What Changes

- **NEW orchestrator pre-parser:** Rust grammar covering `set / cancel / pause / resume / extend / check-remaining` for a single timer. Runs before the existing gemma intent path; matches short-circuit, never reaching the LLM.
- **NEW timer state:** in-orchestrator `Option<Timer>` (single-timer for v1) with id, duration, started_at, paused_at. Persisted to JSON on disk so a Quadlet redeploy doesn't lose a running timer.
- **NEW chime playback:** a dedicated audio sink on the Pi for the timer chime. Per `project_pi_audio_three_sinks`, it needs its own override or it'll silently fall back to HDMI. Chime ducks the radio (~20dB) for its duration, then restores.
- **NEW canned WAVs:** "Timer set for N minutes", "Timer cancelled", "No timer running", "Timer paused", "Timer resumed". Reuses the canned-ack short-circuit lever from `project_followup_canned_confirm_shortcircuit` — instant feedback, no Piper, no LLM.
- **NEW verb rules:**
  - `stop` / `pause` → radio (no regression to current behaviour)
  - `cancel [the] timer` → timer cancel (object always required)
  - `pause [the] timer` / `resume [the] timer` → timer pause/resume
  - `stop everything` / `shut up` → panic verb: silences chime AND stops radio
  - **Context override:** while a chime is playing, bare `stop` silences the chime regardless of grammar match
- **NEW failure UX:** unmatched timer-ish phrases get a deterministic "I didn't catch that" rather than falling through to gemma (which has no timer tools registered in this design).
- **Gemma is NOT modified:** no timer tools added to the LLM tool surface. The orchestrator's pre-parser handles all timer phrases or rejects them.

## Capabilities

### New Capabilities

- `voice-timers`: Voice-initiated single-timer with set / cancel / pause / resume / extend / check-remaining, plus a chime that ducks active radio and a panic verb. Scope is v1: one timer at a time, English grammar, no named timers.

### Modified Capabilities

- `speech-understanding`: Introduces a deterministic pre-parser layer that runs before the gemma intent path. Timer-matching utterances are claimed by the pre-parser and never reach the LLM. Unmatched timer-ish phrases produce a fixed "I didn't catch that" response rather than falling through to gemma.
- `audio-duck-on-wake`: Extends the ducking model to a second trigger source (timer chime), in addition to the existing wake-word trigger. Chime duck is duration-bounded by the chime itself; wake-word duck behaviour is unchanged.
- `spoken-response`: Adds canned-WAV variants for the timer ack set ("Timer set for N minutes", "Timer cancelled", "No timer running", "Timer paused", "Timer resumed", "Stopped everything"). Generated once at deploy time, played directly without Piper.
- `pi-deployment`: Adds a dedicated audio sink override for the timer chime, parallel to the existing canned-ack / Piper / mpv overrides.

## Impact

- **Code:**
  - `crates/radiobox-orchestrator/` — new `timer` module (state, persistence, chime trigger), new pre-parser stage in the request pipeline.
  - `crates/radiobox-orchestrator/` — new HTTP endpoints (or internal API) for the satellite to play the chime through the dedicated sink.
  - `satellite/` — chime playback path through the new sink override.
  - System prompt / tool declarations — **no changes** (gemma never sees timers).
- **APIs / external surface:**
  - Internal: orchestrator → satellite chime trigger (likely reuses the existing canned-ack mechanism with a different sink).
  - External: none.
- **Tests / fixtures:**
  - New audio fixtures under `sounds/`: `set-10-minute-timer.wav`, `cancel-the-timer.wav`, `pause-the-timer.wav`, `resume-the-timer.wav`, `how-long-left.wav`, `stop-everything.wav`.
  - New unit tests for the pre-parser grammar (Rust) — exhaustive coverage of supported phrasings.
  - Integration test: timer fires while radio is playing → chime ducks radio → restores.
  - Integration test: bare `stop` during chime silences chime, not radio.
- **Deployment:**
  - New canned WAV assets baked into the orchestrator image.
  - Per-host audio sink override for the chime in the Quadlet env / asound.conf.
- **Dependencies:**
  - Add: none (Rust grammar is hand-rolled; no new crates expected beyond existing tokio/axum).
  - Remove: none.
- **Risk:**
  - Grammar misses a common phrasing → user gets "I didn't catch that" repeatedly. Mitigated by exhaustive test coverage of the supported phrasings before ship, plus explicit user-facing docs ("say: set a 10 minute timer").
  - Chime sink misconfigured → falls back to HDMI silently (`project_pi_audio_three_sinks`). Mitigated by an explicit deploy-time check that the chime sink resolves.
  - Persistence corruption → orchestrator startup with a malformed timer JSON should log and discard, not crash. Mitigated by defensive parsing.
  - Multi-timer demand emerges quickly → grammar grows, state changes from `Option<Timer>` to `Vec<Timer>`. Designed to be additive; v1 single-timer is intentional scope.

## Phase

Phase 3 (on-host containers). All work is in the orchestrator container plus a small satellite-side audio sink change. No Phase 4/5 capabilities required.
