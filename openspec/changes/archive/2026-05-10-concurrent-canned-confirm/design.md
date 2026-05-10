## Context

The optimistic-play hot path in [crates/radiobox-orchestrator/src/http.rs](crates/radiobox-orchestrator/src/http.rs) sequentially `await`s `speak_confirm` then `execute_resolve_and_play`. Measured warm on UTM (2026-05-10): `voice.intent` 839 ms → `orch.tts.confirm` (Piper) 2074 ms → `orch.resolve` (incl. `resolver.mpv.first_playing`) 6475 ms — sequential sum 9388 ms. The user hears a 2.7 s silence between the satellite-local "Right o" canned ack and the orchestrator's spoken "Playing Radio 4" confirmation. The satellite already plays baked WAVs locally for the wake-detect ack and exposes a loopback HTTP server with `/chime/start` + `/chime/stop` (`satellite/src/wakeword.py:895`). The orchestrator already reaches the satellite via `RADIOBOX_SATELLITE_URL` (`crates/radiobox-orchestrator/src/config.rs:26`) using a small `chime.rs` client, and the canned manifest at [sounds/canned/manifest.toml](sounds/canned/manifest.toml) already includes the live-radio confirmation phrases (`playing_radio_1`–`playing_asian_network`) and the post-action verbs (`stopped`, `paused`, `resumed`).

Two complementary changes are needed:
1. **Concurrency**: replace the sequential `await`s with `tokio::join!` for paths where the confirmation phrase cannot be wrong (LiveStation play; Stop/Pause/Resume).
2. **Canned short-circuit**: when the confirmation text matches a baked phrase id, skip Piper and trigger the satellite's local canned-WAV playback via a new `/play-canned/<id>` endpoint.

Done together, gap (b) drops from ~2.7 s to ~0.6 s and total wall-clock from ~9.4 s to ~7.3 s on UTM warm. Either alone is half a win, and canned-without-concurrency just relocates the silence (it would shift latency from before the spoken confirmation to between the spoken confirmation and the audio stream).

## Goals / Non-Goals

**Goals:**
- Reduce gap (b) on the live-radio path to <1 s warm on UTM.
- Reduce total wall-clock on the live-radio path by ≥1.5 s warm on UTM.
- Apply the same concurrency win to the post-action path (Stop / Pause / Resume) where the most-used STOP turn lives.
- Preserve the existing TTS diagnostic shape so `/listen` response readers don't need to change.
- Stay strictly orchestrator + satellite — no resolver, MCP, or speech-understanding changes.
- Each step is independently shippable, with a test that asserts the next step's precondition before that step lands.

**Non-Goals:**
- The deferred-play (Programme title) path stays sequential. Speaking before resolution would risk speaking a wrong title — that requirement is unchanged.
- The gemma stop-refusal accuracy bug (3-of-5 first-try misses) is a separate change about voice-intent reliability, not latency.
- No model swaps. The latency-vs-accuracy decision in `project_latency_observability` memory still stands.
- No change to `resolver.mpv.first_playing` (~4.5 s HLS warm-up). That's gap (c), not (b).
- No change to the timer dispatch path. It already uses the canned-WAV mechanism via the response payload's `canned_ack` field; it has no resolver call to overlap with, so concurrency doesn't apply.

## Decisions

### D1: Use `tokio::join!`, not `tokio::spawn`, for the parallel pair

`tokio::join!` polls both futures on the same task and returns once both complete, with structured error propagation. `tokio::spawn` would require explicit `JoinHandle` management and risks orphaning the confirmation if the resolver future is cancelled.

The two arms are:
- **Confirmation arm**: `speak_confirm(state, &confirmation)` → returns `Option<TtsDiagnostic>`. Best-effort (TTS failures must not turn a successful playback into a failure — see `spoken-response` requirement "TTS failures do not override command outcomes").
- **Resolve arm**: `execute_resolve_and_play(state, tool, content_type, name, heard_text)` → returns `Result<Value, AppError>`. Authoritative; its outcome drives the response.

Pseudocode for the live-radio path:

```rust
async fn execute_voice_play(...) -> Result<Value, VoiceExecutionError> {
    let (confirmation_tts, resolve_result) = tokio::join!(
        speak_confirm(state, &confirmation),
        execute_resolve_and_play(state, tool, content_type, name, heard_text),
    );
    match resolve_result {
        Ok(mut result) => { attach_tts_diagnostic(&mut result, confirmation_tts); Ok(result) }
        Err(source) => Err(VoiceExecutionError {
            source, confirmation_tts, error_tts: None, speak_error_on_failure: true,
        }),
    }
}
```

**Alternative considered**: spawn the confirmation as a fire-and-forget `tokio::spawn` and not await it. Rejected because the diagnostic still needs to be attached to the response, and a cancelled spawn produces no diagnostic — observability regression for TTS reliability tracking.

### D2: Canned short-circuit lives inside `speak_confirm`, not at the call site

Three options were considered:

(a) **Inside `speak_confirm`** (chosen): every call site keeps calling `speak_confirm(text)`; the function checks an in-process lookup table and either RPCs the satellite for a canned WAV or falls back to Piper. Call sites are unchanged.
(b) Wrapping `speak_confirm` at each of the ~6 call sites with a `try_canned_first(text).or_else(speak_confirm)` shim. Rejected — six places to keep in sync, and the lookup table would either need to be passed as state or made global (same end state, more boilerplate).
(c) Pre-computing a `canned_ack` field on the response and short-circuiting outside the speak path. Rejected — that's the existing timer-payload mechanism, which delivers the canned WAV at end-of-response. We need the canned to play *concurrently with* `execute_resolve_and_play`, not after it.

The lookup table is a small `HashMap<&'static str, &'static str>` (or `phf` if we want it perfect-hashed; `HashMap` is fine for ~20 entries) initialised once via `OnceLock`. Keys are the exact confirmation strings produced by the existing `confirmation_for_*` builders ("Playing Radio 4." → `playing_radio_4`). Source of truth for both the strings and the ids is [sounds/canned/manifest.toml](sounds/canned/manifest.toml); the table just mirrors the `[live_radio]` and `[playback]` sections.

### D3: New satellite endpoint `POST /play-canned/<id>`, fire-and-forget

Following the `/chime/start` pattern in [satellite/src/wakeword.py:895](satellite/src/wakeword.py#L895), but with these differences:
- Returns 202 (Accepted) immediately after dispatching playback to a background thread (`play_canned_ack`-style helper). The orchestrator's parallel arm doesn't need to wait for the WAV to finish.
- 404 on unknown id with `{"error": "unknown_canned_id", "id": "..."}`. Orchestrator falls back to Piper on 404.
- 503 if the canned-ack manifest is empty (e.g. baked WAVs missing in the image). Same fallback.
- Body is empty; the id is in the path. Avoids JSON-decode overhead on what should be a sub-10-ms RPC.

Why not reuse `/chime/start` with a different `wav_file`? Because `/chime/start` *blocks* until the WAV finishes (so `/chime/stop` can interrupt it). The canned-confirm semantics are fire-and-forget: short WAV (~1.5 s), no need to interrupt, return immediately so the orchestrator can move on. Different endpoint avoids overloading the existing one's semantics.

### D4: TTS diagnostic shape unchanged; new `voice` value `"canned"`

`TtsDiagnostic` currently has `attempted: bool`, `success: bool`, `duration_ms: Option<u64>`, `voice: Option<String>`, etc. (`crates/radiobox-orchestrator/src/tts.rs`). For canned-WAV plays, emit:
- `attempted: true`
- `success: true` if the satellite returned 202
- `duration_ms: Some(<rpc_ms>)` (typically 5–15 ms)
- `voice: Some("canned")` so log-readers can tell the path apart
- `audio_out`, `chars` left `None`

This keeps existing `/listen` response readers working unchanged. The "voice=canned" signal is enough to mine logs for canned-vs-Piper ratios when validating the rollout.

### D5: Step ordering and per-step verification

Three steps land independently. Each merges only after its UTM round confirms the predicted gain.

- **Step A — Parallelise live-radio path with Piper still rendering.** Refactor `execute_voice_play` to use `tokio::join!`. Pre-step: write a unit test that records the wall-clock of the path with mocked-but-realistic delays (Piper 2 s, resolver 6 s) and asserts wall-clock ≤ 6.5 s (would be 8 s if sequential). UTM round target: total wall-clock drops from ~9.4 s to ~7.3 s; (b) unchanged at ~2.7 s; (c) drops by ~2 s.
- **Step B — Add satellite `/play-canned/<id>` and the orchestrator lookup.** Pre-step: unit test that calling `speak_confirm("Playing Radio 4.")` POSTs to the satellite's `/play-canned/playing_radio_4` and does NOT call Piper. UTM round target: (b) drops from ~2.7 s to <1 s; total wall-clock unchanged at ~7.3 s.
- **Step C — Parallelise the post-action path** (`execute_voice_post_action`). Pre-step: same wall-clock unit test for the stop path. UTM round target: STOP wall-clock drops from ~3 s to ~1.5 s; first-try STOP latency for the gemma-success case (3 of 5 in the baseline) tightens noticeably.

Each step's UTM round is 5 plays + 5 stops, processed by the existing `scripts/latency-waterfall.py` using `radiobox.span/v1`. Numbers logged in `/tmp/radiobox-baseline/` for before/after comparison.

## Risks / Trade-offs

- **[Risk]** Canned and Piper sinks contend on ALSA when a stop fires during a play confirmation → **Mitigation**: the canned-ack and Piper sinks are already independent ALSA aliases (memory `project_pi_audio_three_sinks`); dmix works across containers thanks to existing `--ipc=host` (memory `project_alsa_dmix_ipc_namespace`). No new contention surface introduced. Stop's canned WAV ("Stopped.") is short and the play canned ("Playing Radio X.") will already have ended by the time a stop turn completes.
- **[Risk]** Satellite `/play-canned/<id>` 404s (e.g. id mismatch after a manifest edit) → **Mitigation**: orchestrator falls back to Piper on 404, logs a `tts.canned_unknown` warning with the id. Test: integration test covering the 404 branch.
- **[Risk]** TTS diagnostic loses fidelity when canned (no `audio_out`, no Piper voice info) → **Mitigation**: the `voice="canned"` marker plus the `duration_ms` distinguishes the path. Existing readers (response envelope shape, log-mining scripts) don't depend on `audio_out` for canned acks (see existing `canned_ack` payload field — `audio_out` was never present there either).
- **[Trade-off]** Concurrency means a TTS failure (e.g. Piper 5xx) and a resolver failure can both happen on the same turn. Today only one path is live at a time. **Resolution**: existing `spoken-response` requirement "TTS failures do not override command outcomes" already covers this; the response-shape requirement that "both attempts surface in additive diagnostics" already exists.
- **[Trade-off]** The lookup table needs hand-maintenance against `manifest.toml` and the `confirmation_for_*` builders. **Resolution**: a unit test reads `manifest.toml` and asserts every live-radio + playback id in the table appears in the manifest (and vice versa). Drift is caught at test time, not in production.
- **[Risk]** Step A landing alone widens (c) by ~0 (no canned change) but moves the resolver wall-clock concurrency surface — if `speak_confirm` panics, behaviour change. **Mitigation**: `tokio::join!` propagates panics into the calling task; today `speak_confirm` returns `Option<TtsDiagnostic>` (never panics on TTS errors), so no new panic surface. Test asserts both arms run to completion under simulated TTS failure.
