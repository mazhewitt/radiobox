## Context

The orchestrator currently routes every wake-word-captured transcript through gemma4:e4b on the Mac Studio for intent recognition. This works well for the BBC-audio command surface but is the wrong shape for timers:

- **Latency-critical:** "set a 10 minute timer" is the most time-sensitive command class. Cold-start LLM latency (`feedback_ranker_cold_start_timeout` memory) is worst here.
- **Closed-form:** timer commands have a small, deterministic grammar — duration + optional name + verb. There is no semantic ambiguity to resolve.
- **Refusal-prone:** gemma4:e4b occasionally returns prose refusals on audio inputs (`project_voice_audio_refusal` memory). Refusing "set a 10 minute timer" is unacceptable UX.
- **Offline value:** the user's expectation is that the kitchen timer works regardless of whether Ollama is reachable. Today's pipeline fails closed if the LLM is down.

The HA community converged on a deterministic intent recogniser that runs *before* the LLM, claiming closed-form commands. We adopt the same shape, but with a stricter rule: unmatched timer-vocabulary phrases produce a deterministic "I didn't catch that" rather than falling through to the LLM (which has no timer tools, so would respond irrelevantly).

## Goals / Non-Goals

**Goals:**

- Timer commands are claimed by a deterministic Rust pre-parser in the orchestrator before any LLM call.
- Time from transcript-receipt to first-audible-ack ≤ 500ms (canned WAVs, no Piper).
- Timer state survives orchestrator restart (Quadlet redeploys are routine).
- Chime ducks active radio (preserves listening context) rather than pausing or stopping it.
- Bare `stop` semantics are unchanged for radio; chime context override only kicks in while a chime is firing.
- All work fits in the existing Phase 3 container shape (orchestrator + satellite Quadlets) — no new services.

**Non-Goals:**

- Multi-timer support. v1 is single-timer; multi is purely additive (state goes from `Option<Timer>` to `Vec<Timer>`, grammar grows).
- Named timers ("pasta timer", "laundry timer"). Same rationale — additive when needed.
- Multilingual grammar. English only. Other languages would need either hand-grammar per language or eventual LLM fallback.
- LLM-based timer fallback. Explicitly excluded — the design is "pre-parser owns the entire timer surface, no LLM involvement."
- New hardware (button for chime ack). Voice ack only.
- Cross-device timer state. Single-host (Pi or UTM); no sync.

## Decisions

### Decision 1 (REVISED 2026-05-10): Gemma tool calls, not pre-parser

We register 7 atomic timer tools with Gemma (`start_timer`, `cancel_timer`, `pause_timer`, `resume_timer`, `extend_timer`, `query_timer`, `stop_everything`) defined in `radiobox-common::tool_schemas`. Gemma converts duration phrases ("ten minutes", "twenty-five minute timer") to integer seconds in the tool arguments and selects the appropriate tool. The orchestrator's `execute_voice_resolved_command` dispatches each tool directly to `TimerService` with no parser intermediary.

**Why (revised):** the original decision below dismissed Gemma tools too quickly. After implementing the pre-parser variant (and an "Option D" `heard_text` override on the audio path), we recognised the pre-parser delivered none of the headline goals on `/listen` (Gemma still ran for ASR; no offline win; no latency win) and only marginal ones on `/say`. The user's prior experience confirmed that prompt-tuning addresses Gemma's refusal/reliability issues. Per `feedback_no_overengineering` ("don't build multiple approaches when the simplest one suffices"), we ripped out ~600 lines of pre-parser code in favour of the Gemma-tool path.

**What's kept from the original architecture:** `TimerService`, `ChimeCoordinator`, satellite chime endpoints, resolver duck/restore, all canned WAVs, asound.conf chime sink, env_rendering — all orthogonal to the dispatch layer. The chime context override (bare "stop" while chime is firing → silence chime) survives as a 10-line inline check at the top of `process_resolved_listen`.

**The original Decision 1 framing (preserved for the historical record):**

> We implement the parser in Rust within `crates/radiobox-orchestrator/`, using either a small parser-combinator approach (e.g. `nom`) or direct regex. No external NLU service, no embedded LLM, no LSTM intent classifier. The entire English timer grammar fits in ~50 lines. Anything more sophisticated is over-investment. The parser must be deterministic, fast, and testable — a hand-rolled grammar is all three.
>
> Alternatives considered (now reversed):
> - Gemma tool calls — REJECTED at the time on grounds of cold-start latency, refusal behaviour, and Ollama dependency. **Reversed**: latency was no different from the pre-parser on /listen (still need ASR); refusal is prompt-tunable; Ollama dependency is unchanged either way.
> - Hybrid: pre-parser + Gemma fallback — REJECTED at the time as two paths. Still rejected.
> - Dedicated NLU model — REJECTED as over-investment. Still rejected.

### Decision 1b (open): local ASR for true offline support

The Gemma-tool path still requires Ollama because Gemma does ASR on `/listen`. A future change should evaluate adding a local ASR (Moonshine Tiny, whisper.cpp tiny, vosk) on the Pi to:

- Truly close the offline-Ollama goal for `/listen` (timer commands work when Mac Studio is unreachable)
- Reduce latency by sending `Input::Text` to Gemma instead of `Input::Audio` for non-timer commands too
- Optionally re-introduce a deterministic pre-parser layer at that point — but only because the local ASR makes it cheap (transcript is local) and useful (offline win is real)

Out of scope for voice-timers; tracked as a follow-up.

### Decision 2: Timer state in the orchestrator, JSON on disk

Timer state lives as `Option<Timer>` in the Rust orchestrator process, persisted to `/var/lib/radiobox/timer.json` (or analogous path inside the orchestrator container with a named volume mount). Reads on every command, writes on every state transition.

```rust
struct Timer {
    id: Uuid,
    duration: Duration,
    started_at: SystemTime,
    paused_at: Option<SystemTime>,
}
```

**Why:** JSON-on-disk is the simplest persistence that survives Quadlet redeploys. Single-timer means no need for a real database. SystemTime (wall clock) is the right basis because we want timers to fire at the wall-clock time the user expected, even across restarts.

**Alternatives considered:**

- **In-memory only.** Rejected — Quadlet redeploys would lose timers, eroding trust.
- **SQLite / sled.** Over-investment for a single `Option<Timer>`. Trivial to upgrade later.
- **Monotonic clock instead of wall clock.** Rejected because monotonic stops during sleep/restart, and we want the timer to fire at the originally-intended wall-clock time even if the orchestrator was down.

### Decision 3: Chime ducks the radio via volume attenuation, not pause

When the chime fires while radio is playing, the orchestrator instructs the resolver to attenuate playback volume by ~20dB (a clearly-audible-but-not-silent reduction), then restores the original volume when the chime ends. Radio is never paused.

**Why:** preserves listening context. Pausing live radio means HLS segments rotate during the pause and the user comes back to a different point in the broadcast (or silence). Volume attenuation keeps the user in their stream.

**Alternatives considered:**

- **Pause radio during chime.** Rejected — breaks live-radio continuity.
- **Stop radio during chime.** Even worse — fully loses context.
- **Mix chime over radio at full volume on both.** Considered. Rejected because the chime would be hard to hear over loud radio, and ducking is the conventional UX pattern for this case.

### Decision 4: Bare `stop` is context-sensitive only during chime

Outside of a firing chime, bare `stop` retains its current behaviour (radio playback control, resolves through the existing LLM intent path). Only while a chime is actively playing does the pre-parser's context override claim bare `stop` for chime silence.

**Why:** this is the path of least surprise. Users have a model of `stop` = "stop the audio" — when there's a beeping timer, the audio they want stopped is the beep. When there's no beep, it's the radio.

**Alternatives considered:**

- **Always require explicit object** (`stop the radio` / `cancel the timer`). Rejected because it breaks today's "stop" → radio behaviour for no UX gain.
- **Pre-parser claims `stop` always, routes to whichever is active.** Subtly different from current behaviour — would also handle the no-radio-no-timer case differently. Not worth the divergence.

### Decision 5: Verb separation — "stop/pause" for radio, "cancel/pause-the-timer/resume-the-timer" for timer

Timer verbs always require an explicit object (`the timer`). Bare `stop` and `pause` always route to radio (with the chime context override above). This is the same convention used by HA, Alexa, and Google.

**Why:** verbs naturally don't collide. "Cancel the timer" doesn't ambiguously mean "cancel the radio" because nobody says that. "Stop" defaulting to radio matches today's behaviour. The household has one rule to learn: "say *cancel* for timers, *stop* for radio."

### Decision 6: Canned WAVs for fixed acks, Piper only for variable text

All acks where the spoken text is known at deploy time use canned WAVs generated from the same Piper voice. Only "how long left" (variable duration) uses live Piper synthesis.

**Why:** sub-500ms acknowledgement latency, no dependency on Piper container being up. Reuses the canned-ack lever from `project_followup_canned_confirm_shortcircuit`.

The set is small enough to enumerate at build time:

- `timer-set-{1..60}-minutes.wav` (60 files) — covers the realistic range
- `timer-set-{90,120}-minutes.wav` (2 files) — round-number long durations
- `added-{1..30}-minutes.wav` (30 files)
- `timer-cancelled.wav`, `timer-paused.wav`, `timer-resumed.wav`, `no-timer-running.wav`, `stopped-everything.wav`, `i-didnt-catch-that.wav`

Total: ~100 small WAVs, generated once at image-build time.

For unusual durations (e.g. "set a 7-second timer" or "set a 47-minute timer"), the orchestrator falls back to live Piper synthesis. The pre-parser still claims the command; only the ack path differs.

### Decision 7: Dedicated chime audio sink on the Pi

Per the three-sinks memory (`project_pi_audio_three_sinks`), each playback path on the Pi needs its own ALSA alias or it silently falls back to HDMI. We add a fourth sink (`RADIOBOX_CHIME_DEVICE`) for the chime, configured in `asound.conf` and passed to the satellite container.

All four sinks share the same physical output (USB DAC) via dmix. Per `project_alsa_dmix_ipc_namespace`, this requires `--ipc=host` on the satellite container — already configured for canned-ack and Piper, so no new container flag.

### Decision 8: Pre-parser rejection is sticky for timer-vocabulary utterances

If the pre-parser detects "timer vocabulary" but no rule matches, it produces a deterministic "I didn't catch that" rather than letting the LLM see the utterance. This is a conscious narrowing — we'd rather give the user an honest miss than have gemma respond with something irrelevant.

**Why:** gemma has no timer tools registered (by design). If we let timer-ish phrases fall through, the LLM would either say "I can't help with that" (the refusal pattern) or invent some other interpretation. Both are worse than a clean miss.

**How "timer vocabulary" is detected:** narrowly. The utterance must contain the literal word `timer`, OR match a duration-only pattern like `[N] [unit]` (e.g. "ten minutes") with no other recognisable content. General time references like "what was on Radio 4 ten minutes ago" do NOT trigger rejection — they fall through normally.

## Risks / Trade-offs

- **Grammar misses common phrasings → repeated "I didn't catch that"** → Mitigated by exhaustive test coverage of supported phrasings, plus a documented user-facing "say: set a 10 minute timer" hint card. Easy to extend the grammar in response to misses observed in real use.
- **Chime sink misconfigured → falls back to HDMI silently** → Mitigated by an explicit deploy-time check that the chime sink alias resolves, with the playbook failing if not.
- **Persistence corruption → orchestrator crash on startup** → Mitigated by defensive parsing: malformed timer.json is logged at WARN and discarded; the orchestrator starts with empty timer state rather than crashing.
- **Wall-clock skew across restart → timer fires at wrong time** → Acceptable. NTP is reliable on the Pi; small skews (sub-second) don't matter for kitchen-timer use cases.
- **Multi-timer demand emerges quickly → grammar and state both change** → Designed to be additive. Grammar grows by ~30 lines, state goes `Option<Timer>` → `Vec<Timer>` keyed by id. No spec breakage for users who only ever set one timer.
- **Chime+radio ducking misbehaves on resolver** → Volume attenuation is a new resolver capability that needs implementing. If the resolver doesn't support attenuation, fallback is to skip ducking (chime competes with radio audio). Add resolver attenuate endpoint as a tasks item.
- **Pre-parser claims an utterance the user actually meant for the radio** → Unlikely given verb separation, but possible (e.g. "cancel" without "the timer"). Mitigated by always requiring the object on cancel/pause-timer/resume-timer.

## Migration Plan

This is a green-field capability — no existing timer behaviour to migrate from. Deployment shape:

1. Build canned WAV assets in CI (Piper TTS over a fixed list of strings, baked into the orchestrator image).
2. Add `RADIOBOX_CHIME_DEVICE` to per-host inventory; add chime alias to `asound.conf` template.
3. Roll new orchestrator image to UTM first (per `feedback_pi_mirrors_utm`), validate with the new audio fixtures.
4. Roll to Pi.
5. No rollback complexity — feature is purely additive. Disabling is a config flag away if needed (`RADIOBOX_TIMERS_ENABLED=false`).

## Open Questions

None blocking implementation. The product calls (single-timer, duck radio, panic verb, spoken empty-cancel response) were resolved during proposal. Implementation-time questions:

- **Chime WAV selection** — what does the chime actually sound like? Punt to the operator: ship a default and allow override via `RADIOBOX_CHIME_FILE`. The audio designer (i.e. the user) can pick later.
- **Resolver volume-attenuate API surface** — exact endpoint shape is a resolver implementation detail; design the orchestrator side to be resilient to either an absolute-volume API or a delta-dB API.
