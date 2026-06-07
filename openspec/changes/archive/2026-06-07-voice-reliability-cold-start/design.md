## Context

The orchestrator runs on the Pi; ASR (whisper.cpp, `:8645`) and gemma (Ollama, `:11434`) run on the Mac Studio over WireGuard. Today the orchestrator primes Ollama exactly once, fire-and-forget, in `run_server` (`prime_voice_model`). A prior change (`tighten-voice-turn-latency-budget` D3) deliberately removed the old 3-minute keep-alive ping because the native `/api/chat` `keep_alive` field keeps the model resident *between user turns*.

That reasoning holds for short gaps but not for the two failure modes seen on 2026-06-07:

1. **Mac Studio (re)start.** Ollama on the Mac Studio is a GUI app with no launchd autostart ([[project_followup_ollama_macstudio_autostart]]); after a reboot or manual start it comes up *after* the orchestrator's one-shot boot warmup has already run (and failed against a then-unreachable host). The model is cold until the first user turn pays for it.
2. **No ASR warmup at all.** `AsrClient` defers its handshake to the first `transcribe`, and whisper pays Metal-kernel compilation on the first call after the server starts. The first transcription of the day exceeds the 1500 ms client timeout (`RADIOBOX_ASR_TIMEOUT_MS`) and is reported to the user as "I couldn't understand you."

Once both are warm, observed latencies are ASR 334–522 ms and gemma scoped ~hundreds of ms — fine. The problem is purely the cold first-of-day turn.

A third, smaller issue compounds the volume experience: PlaybackControlSkill's volume claims are fully anchored regexes (`mod.rs:92–100`). A mis-transcribed "quieter" → "quanta" misses them and falls into the aggregator, which — when gemma is also cold — took ~14 s and returned `outcome:internal` (no tool picked). The user heard 14 s of silence, twice, before the exact `set volume 7` worked.

## Goals / Non-Goals

**Goals:**
- The first command after any idle gap (overnight, Mac Studio restart, ASR restart) is warm — no client-timeout failure, no multi-second cold latency.
- A single warmth mechanism covers both ASR and gemma and self-heals when a Mac Studio service restarts.
- Legitimate natural-language volume phrasings reach the fast regex path instead of the aggregator.

**Non-Goals:**
- Improving ASR *accuracy* (AEC during music, accent robustness). "quanta" being produced at all is an ASR-quality problem tracked elsewhere; this change does not try to fix the transcription.
- Deterministically recovering arbitrary ASR garbage into commands (see Decision 3 — this is not reliably possible).
- Building an audible "say that again?" re-prompt — that needs the re-listen window from `continued-conversation-no-rewake` and stays out of scope ([[scoped-dispatch-ask-again-on-failure]]).
- Changing the volume level→percent mapping curve (`volume-set-perceptual-feel`).

## Decisions

### Decision 1 — Periodic warm loop, not boot-only, for both services

Re-introduce a low-rate background task that warms **both** ASR and gemma on a fixed interval, replacing the boot-only `prime_voice_model` spawn. This is the minimal thing that heals a Mac-Studio-comes-up-late scenario: whenever either service (re)starts, the next tick pulls its model resident before the user's first command.

- **Why not boot-only (status quo):** fails exactly the observed case — the warm ran before Ollama was reachable.
- **Why not lazy "warm before first command after idle":** that pushes the cold cost onto the user's turn, which is the latency we are trying to remove.
- **Reconciling with the prior ping-loop removal:** that change removed the ping as a *keep_alive substitute between turns*; `keep_alive` still does that job. We are adding it back for a *different* reason — cross-host service-restart recovery — which the prior change did not cover. Keep `keep_alive` long so each tick is a cheap no-op once the model is resident.
- **Interval:** short enough to make the morning window reliably warm, long enough to be negligible traffic over WireGuard. Tuned in tasks (see Open Questions); start around a few minutes.

### Decision 2 — ASR warmup transcribes an embedded silence WAV

Add an ASR warmup that POSTs a tiny embedded WAV (≈0.5 s silence) to the Transcribe RPC and discards the result — the same trick `eval_asr.rs --no-warmup=false` already uses. Embed the bytes in the binary so there is no runtime file dependency. The warm task calls this alongside the gemma warmup each tick. Failures are logged and ignored (must never delay the HTTP listener or crash the loop).

### Decision 3 — Widen the volume claim to enumerated natural forms; be honest about garbage

Extend the playback-control volume regexes to cover the legitimate phrasings users actually say that currently miss — e.g. "quiet"/"quieten", "turn it down a bit", "lower"/"lower the volume", "a bit louder/quieter", "down/up a bit". Keep every entry **fully anchored to the whole stripped utterance** so the early playback claim slot cannot steal from BBC/Spotify/other skills (the existing comment at `mod.rs:206` depends on this).

Optionally add a *conservative* fuzzy snap: only when the entire stripped utterance is a single token within a very small edit distance of a known volume verb. **Caveat, stated plainly:** the specific 2026-06-07 token "quanta" is edit-distance ~4–5 from "quieter" and is not phonetically close either, so no safe deterministic rule recovers it. We widen what we *can* enumerate and rely on Decision 1 to make any genuine fallthrough fast (a warm aggregator is ~1–2 s, not 14 s) rather than pretend we can rescue arbitrary mis-transcriptions. This is why the proposal folds `orchestrator-llm-picks-no-tool` in as the failure *class we bound*, not a bug we fully eliminate.

## Risks / Trade-offs

- **Re-adding a ping loop contradicts a prior latency decision** → Mitigation: long `keep_alive` makes ticks no-ops once resident; document the distinct cross-host-restart rationale; keep the interval conservative.
- **Widening the volume regex could steal utterances from other skills** → Mitigation: whole-utterance anchoring + regression tests asserting "play radio 4", "set a five minute timer", "stop everything" still do NOT claim.
- **Fuzzy snap false-positives** (a genuinely different short command snapped to volume) → Mitigation: single-token-only, very small distance, applied after all real regexes miss and before fallthrough; gated by tests. If it can't be made safe, ship the enumerated widening alone.
- **Warm traffic over WireGuard/gluetun** → negligible (one tiny transcribe + one chat ping per interval).

## Migration Plan

- Pure additive code in the orchestrator crate. No new Quadlet units → `update.yml` (`make deploy-utm`, then Pi) suffices; not a from-scratch bootstrap change.
- Bump the orchestrator image tag in `group_vars` ([[feedback_image_tag_pinned_in_group_vars]]) and restart the unit ([[feedback_env_only_change_needs_restart]]).
- Rollback: revert the commit and redeploy; warm loop is self-contained and side-effect-free.

## Open Questions

- **Warm interval** — needs an empirical look at the Mac Studio gemma eviction window and acceptable morning-warm latency. Resolve during apply with a quick measurement.
- **Keep the fuzzy snap or ship enumerated-only?** Decide once the corpus shows which near-miss forms actually recur.
- **Audible fast-fail re-prompt** — deferred to `continued-conversation-no-rewake`; revisit after this lands.
