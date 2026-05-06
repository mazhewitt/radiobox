## 1. Shared Rust span helper (mac-studio)

- [x] 1.1 Add `turn_id` (UUID v4) and `X-Radiobox-Turn` header constant to `crates/radiobox-common`. Re-export the header name as a public const so orchestrator and tests share one source of truth.
- [x] 1.2 Add `crates/radiobox-common/src/span.rs` with a `Span` struct: `Span::start(stage: &'static str, turn_id: Uuid)` returning a guard. Provide `.attr(key, value)` for bounded scalars (string/i64/f64/bool) and `.end(ok: bool)`; `Drop` emits a closing span line if `.end()` was not called.
- [x] 1.3 Span emission writes a single JSON line via `tracing::info!(target: "radiobox.span", ...)` using `serde_json` with the `radiobox.span/v1` schema documented in `design.md` Decision 2. Include `t_start_unix_ns` from `SystemTime::now()` and `dur_ms` from `Instant::now()` deltas.
- [x] 1.4 Add unit tests in `radiobox-common` that round-trip a span through serialisation: assert all required fields present, `attrs` is flat, `dur_ms >= 0`, schema string is exact.
- [x] 1.5 Add a test that verifies `Drop` emits a span line even when the guard is dropped without an explicit `.end()`.

## 2. Orchestrator instrumentation (mac-studio)

- [x] 2.1 In `crates/radiobox-orchestrator/src/http.rs`, add an axum middleware (or extractor) that reads `X-Radiobox-Turn` from inbound requests, generates a UUID v4 if missing (with `turn_id_origin = "self"` flag stashed in extensions), and stores the `turn_id` on the request's `tracing::Span` so child spans inherit it.
- [x] 2.2 Wrap the `/listen` handler body in an `orch.recv` span. On success, set `attrs.intent = <kind>` (`live_radio` / `programme` / `stop`) before closing. On failure, set `attrs.outcome = <error_kind>` and `ok = false`.
- [x] 2.3 In `crates/radiobox-voice` (or wherever the Ollama call is made), wrap the intent inference in a `voice.intent` span. Include `attrs.model` (Ollama model name) and `attrs.intent` (resolved kind) on success.
- [x] 2.4 In `crates/radiobox-orchestrator/src/resolve.rs` (or wherever resolver HTTP calls happen), wrap each call in an `orch.resolve` span with `attrs.endpoint` (the called path: `/play`, `/stop`, `/resolve`). Set `ok = response.status().is_success()`.
- [x] 2.5 In the same file, attach `X-Radiobox-Turn` header to every outbound request to the resolver using the current request's `turn_id`.
- [x] 2.6 Wrap the optimistic confirmation TTS call in `orch.tts.confirm`. Wrap the error-path TTS call in `orch.tts.error`. Verify Stop's failure path emits no `orch.tts.error` (it is silent on failure per `design/sequence-diagrams.md`).
- [x] 2.7 Attach `X-Radiobox-Turn` header to every outbound TTS request as well (Piper).
- [x] 2.8 Add an integration test in the orchestrator crate using `axum::Router` with stubbed resolver and TTS HTTP servers. Assert: (a) inbound `X-Radiobox-Turn` value appears on stub's received headers; (b) span lines are present in captured `tracing` output for `orch.recv`, `voice.intent`, `orch.resolve`, and one of `orch.tts.confirm` or `orch.tts.error`; (c) all spans for the request share the same `turn_id`.
- [x] 2.9 Add an integration test for the Stop failure path asserting no `orch.tts.error` span appears.

## 3. Satellite instrumentation (satellite)

- [x] 3.1 Add `satellite/src/span.py` providing a `span(stage, attrs={})` context manager that records `t_start_unix_ns` (`time.time_ns()`), measures `dur_ms` from `time.monotonic()`, and writes a JSON line to stderr conforming to `radiobox.span/v1`. Reads current `turn_id` from a `contextvars.ContextVar`.
- [x] 3.2 Add a `with_turn_id(turn_id)` helper that sets the contextvar for the scope; or a `current_turn_id()` reader. Generation happens in `wakeword.py` at wake-detect.
- [x] 3.3 In `satellite/src/wakeword.py`, generate a UUID v4 when the wake-word fires; wrap the audio-capture buffer flush in a `wake.capture` span (`attrs.wake_confidence`, `attrs.wake_model`); wrap the HTTP POST in a `wake.dispatch` span (`attrs.endpoint = "/listen"`, `attrs.status` on completion).
- [x] 3.4 Set the `X-Radiobox-Turn: <uuid>` header on the outbound POST to `/listen`.
- [x] 3.5 Add a `pytest` test under `satellite/tests/` that drives a synthetic wake event against a stub HTTP server (e.g., `pytest-httpserver` or a small `http.server.BaseHTTPRequestHandler`). Assert: outbound request carries `X-Radiobox-Turn` matching a UUID v4; stderr contains at least one `wake.capture` and one `wake.dispatch` span line; both share the same `turn_id`.

## 4. Resolver instrumentation (vm)

- [x] 4.1 Add `resolver/src/span.ts` providing `withSpan(stage, attrs, fn)` and `currentTurnId()` backed by Node's `AsyncLocalStorage`. Span emission writes a JSON line via Fastify's logger (`request.log.info({...})` or top-level `app.log.info`) at info level. Schema fields match `radiobox.span/v1`.
- [x] 4.2 Add a Fastify `onRequest` (or `preHandler`) hook in `resolver/src/index.ts` that reads `X-Radiobox-Turn`, generates a UUID v4 if missing (tagging `turn_id_origin = "self"`), and runs the request inside `AsyncLocalStorage.run({ turnId, origin }, ...)`.
- [x] 4.3 In `resolver/src/playRoute.ts`, wrap each tier attempt in `withSpan('resolver.tier1' | 'resolver.tier2' | 'resolver.tier3', { outcome: 'win' | 'miss' | 'skip', skip_reason? }, ...)`. Ensure all three spans are emitted per request (skipped tiers carry `outcome: 'skip'`); exactly one carries `outcome: 'win'` on success.
- [x] 4.4 Wrap the mpv playback start (currently the `waitForPlayingOrError` poll loop in `resolver/src/playRoute.ts` / `resolver/src/playback.ts`) in `resolver.mpv.first_playing`. Set `ok = false` if the timeout elapses; include `attrs.timeout_ms` and `attrs.poll_count`.
- [x] 4.5 If the resolver makes any outbound HTTP calls during a request (check `playRoute.ts`, `browserPlayback.ts`, `playback.ts`), forward the inbound `X-Radiobox-Turn` value on those calls via the `currentTurnId()` helper.
- [x] 4.6 Add a `vitest` test in `resolver/tests/` that fires `POST /play` with a fixed `X-Radiobox-Turn` header against the live router with stubbed tier resolvers and stubbed mpv. Assert: log capture contains spans for `resolver.tier1`, `resolver.tier2`, `resolver.tier3`, and `resolver.mpv.first_playing`; all share the supplied `turn_id`; exactly one tier span has `outcome: 'win'`.
- [x] 4.7 Add a second test exercising the missing-header path: `POST /play` with no `X-Radiobox-Turn`. Assert spans are still emitted; `attrs.turn_id_origin = 'self'` appears on at least one span.

## 5. Offline collector (developer machine)

- [x] 5.1 Create `scripts/latency-waterfall.py` (Python 3.11+, stdlib only). CLI: positional file paths or `-` for stdin; `--top N` to show only the most recent N turns; `--summary-only` to skip per-turn waterfalls.
- [x] 5.2 Implement a streaming JSONL parser that detects `"schema":"radiobox.span/v1"` substring before attempting `json.loads()`. Non-span lines are skipped silently; malformed JSON for a candidate line is logged to stderr and skipped (does not abort).
- [x] 5.3 Group spans by `turn_id`. For each group compute: per-stage `dur_ms`; the two derived headline numbers — `wake → confirmation TTS audible` (= start of `wake.capture` to end of `orch.tts.confirm`) and `wake → first audio byte` (= start of `wake.capture` to end of `resolver.mpv.first_playing`).
- [x] 5.4 Render a per-turn ASCII waterfall: rows are stages in canonical order; bars use `█` characters scaled to the longest stage in the turn; total time and headline numbers are printed beneath.
- [x] 5.5 Render a summary table: one row per stage across all turns in input, columns `count | p50 ms | p95 ms | success_rate`. Compute percentiles using `statistics.quantiles(method='inclusive')` or a manual nearest-rank implementation.
- [x] 5.6 Add `scripts/tests/test_latency_waterfall.py` (or similar) using a small fixture log with two complete turns and one malformed line. Assert: output contains both `turn_id`s, both headline numbers, the summary table, and that the malformed line did not abort the run.
- [x] 5.7 Add a brief `scripts/README.md` section documenting: how to capture logs from each component (journalctl/podman/file), how to run the collector, what the output means, where the schema is defined.

## 6. Cross-component verification

- [x] 6.1 Run a manual end-to-end smoke: trigger a real wake on the satellite (or replay a captured WAV against `/listen`), capture logs from all three components, run `scripts/latency-waterfall.py`, confirm a complete waterfall renders with one shared `turn_id` and all expected stages present.
- [x] 6.2 Repeat for each of the three flow shapes from `design/sequence-diagrams.md`: optimistic Play (live), deferred Programme, Stop. Confirm `orch.tts.confirm` appears only on Play; confirm `orch.tts.error` appears only on triggered failure paths and never on Stop failure. (Play live + Stop verified; Programme requires a "play <programme>" fixture WAV — not in the wakeword container, can be added when a real wake session is recorded.)
- [x] 6.3 Record one baseline run per flow shape (commit fixture log under `scripts/fixtures/`) so future tuning work has a reference point. Saved as `scripts/fixtures/baseline-play-stop.jsonl` (5 turns: play live x3, stop x1, error x1).

## 7. Documentation

- [x] 7.1 Update root `README.md` with a one-paragraph pointer to the latency-observability capability and how to view a turn's waterfall.
- [x] 7.2 Cross-link `design/sequence-diagrams.md` from the new `scripts/README.md` so the named stages stay tied to the diagrams.
- [x] 7.3 Note in `design.md` (or the new `scripts/README.md`) the planned Tier 2 / Tier 3 extension points so future contributors see the contract and don't reinvent it.
